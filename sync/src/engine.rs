//! Identity, peers and replica in one directory, and the step that brings the
//! application's data and the replica together.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, ensure, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::data::*;
use crate::record::*;
use crate::replica::{Ctx, PeerState, Replica};
use crate::scan::{self, Device};
use crate::{files, Host};

const IDENTITY: &str = "identity.json";
const PEERS: &str = "peers.json";
const REPLICA: &str = "replica.json";
const BEFORE: &str = "bookmarks-before-sync.json";

pub(crate) fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn unb64(s: &str) -> Result<Vec<u8>> {
    ensure!(s.len() <= 256, "value too long");
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .context("not base64")
}

pub(crate) fn key32(s: &str) -> Result<[u8; 32]> {
    unb64(s)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("not a 32-byte key"))
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
    Ok(out)
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Identity {
    private: String,
    public: String,
}

impl Identity {
    pub fn id(&self) -> &str {
        &self.public
    }

    pub fn private_key(&self) -> Result<[u8; 32]> {
        key32(&self.private)
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Peer {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// Proves to each other, over UDP, that they are paired.
    pub pair_key: String,
    /// Where it was last reached, best first.
    #[serde(default)]
    pub addrs: Vec<String>,
    /// We connect to it (we pasted its code); otherwise it connects to us.
    pub connect: bool,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Store {
    peers: Vec<Peer>,
    collections: Collections,
    /// The listening port, kept so that peers find us again.
    port: u16,
}

/// A paired device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// Set by [`crate::Service::peers`].
    pub connected: bool,
    /// When data last arrived from it, milliseconds since 1970; 0 = never.
    pub last_sync: i64,
}

struct State {
    identity: Option<Identity>,
    store: Store,
    replica: Replica,
    /// Pages handed to the application and not yet marked as shown.
    delivering: HashSet<String>,
    /// Raised when everything is asked for again; data from connections made
    /// before is no longer taken, or it would move the positions forward.
    generation: u64,
}

/// What one session's data is tied to: our replica and the peer's.
pub(crate) struct Incoming<'a> {
    pub peer: &'a str,
    pub epoch: &'a str,
    pub peer_epoch: &'a str,
    pub records: Vec<Record>,
    pub upto: u64,
    pub more: bool,
    /// [`Engine::generation`] when the connection's hello was sent.
    pub generation: u64,
}

#[derive(Default)]
pub(crate) struct Step {
    /// The replica has something new to send.
    pub changed: bool,
    /// This was the replica's first completed merge.
    pub first_merge: bool,
}

pub struct Engine {
    dir: PathBuf,
    name: String,
    kind: String,
    clock_offset: AtomicI64,
    state: Mutex<State>,
}

fn new_replica() -> Result<Replica> {
    Ok(Replica::new(b64(&random::<12>()?)))
}

impl Engine {
    /// Load the engine kept in `dir` (nothing is written until pairing).
    /// `name` and `kind` ("computer" or "phone") are shown on other devices.
    pub fn open(dir: &Path, name: &str, kind: &str) -> Result<Engine> {
        let mut identity: Option<Identity> = files::load(dir, IDENTITY)?;
        identity = identity.filter(|i| key32(&i.private).is_ok() && key32(&i.public).is_ok());
        let mut store: Store = files::load(dir, PEERS)?.unwrap_or_default();
        if identity.is_none() {
            store.peers.clear(); // they know a key we no longer have
        }
        let replica = match files::load(dir, REPLICA)? {
            Some(r) if !store.peers.is_empty() => r,
            // Lost, broken or left over from before sync was switched off: a
            // new replica, which deletes nothing.
            _ => new_replica()?,
        };
        Ok(Engine {
            dir: dir.to_path_buf(),
            name: clip(name, MAX_NAME).into(),
            kind: clip(kind, MAX_NAME).into(),
            clock_offset: AtomicI64::new(0),
            state: Mutex::new(State {
                identity,
                store,
                replica,
                delivering: HashSet::new(),
                generation: 0,
            }),
        })
    }

    /// A panic in a host callback must not stop sync for good: the state is
    /// only replaced once a step has succeeded, so it is still consistent.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn now(&self) -> u64 {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        ms.saturating_add(self.clock_offset.load(Ordering::Relaxed))
            .max(0) as u64
    }

    /// For tests: move this engine's clock.
    #[doc(hidden)]
    pub fn set_clock_offset(&self, ms: i64) {
        self.clock_offset.store(ms, Ordering::Relaxed);
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn kind(&self) -> &str {
        &self.kind
    }

    /// This device's identity, made on first use.
    pub(crate) fn identity(&self) -> Result<Identity> {
        let mut state = self.lock();
        if let Some(i) = &state.identity {
            return Ok(i.clone());
        }
        let params = crate::wire::PATTERN.parse()?;
        let pair = snow::Builder::new(params).generate_keypair()?;
        let identity = Identity {
            private: b64(&pair.private),
            public: b64(&pair.public),
        };
        files::save(&self.dir, IDENTITY, &identity)?;
        state.identity = Some(identity.clone());
        Ok(identity)
    }

    /// This device's id (its public key); `None` before the first pairing.
    pub fn device_id(&self) -> Option<String> {
        self.lock().identity.as_ref().map(|i| i.public.clone())
    }

    pub fn collections(&self) -> Collections {
        self.lock().store.collections
    }

    /// Returns whether a collection that keeps nothing while off (history,
    /// tabs) was switched on again: connections must then be made anew, so
    /// that it is fetched. Use [`crate::Service::set_collections`], which
    /// does that.
    pub fn set_collections(&self, collections: Collections) -> Result<bool> {
        let now = self.now();
        let mut state = self.lock();
        let old = state.store.collections;
        let history = collections.history && !old.history;
        let resumed = history || (collections.tabs && !old.tabs);
        let me = state.identity.as_ref().map_or("", |i| i.id()).to_string();
        let mut replica = state.replica.clone();
        let mut changed = replica.drop_unwanted(&me, collections);
        if resumed && !replica.peers.is_empty() {
            replica.refetch(now, history);
            state.generation += 1;
            changed = true;
        }
        if changed {
            files::save(&self.dir, REPLICA, &replica)?;
            state.replica = replica;
        }
        state.store.collections = collections;
        files::save(&self.dir, PEERS, &state.store)?;
        Ok(resumed)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.lock().generation
    }

    pub fn peers(&self) -> Vec<PeerInfo> {
        let state = self.lock();
        state
            .store
            .peers
            .iter()
            .map(|p| PeerInfo {
                id: p.id.clone(),
                name: p.name.clone(),
                kind: p.kind.clone(),
                connected: false,
                last_sync: state
                    .replica
                    .peers
                    .get(&p.id)
                    .map_or(0, |s| s.last_sync as i64),
            })
            .collect()
    }

    /// The open tabs of the other devices.
    pub fn devices_tabs(&self) -> Vec<DeviceTabs> {
        let state = self.lock();
        let me = state.identity.as_ref().map(|i| i.id()).unwrap_or("");
        if !state.store.collections.tabs {
            return Vec::new();
        }
        state
            .replica
            .collection(TABS)
            .filter(|(id, e)| !e.r.deleted() && *id != me)
            .map(|(id, e)| DeviceTabs {
                id: id.clone(),
                name: clip(e.r.str("name"), MAX_NAME).into(),
                kind: clip(e.r.str("kind"), MAX_NAME).into(),
                at: e.r.u64("at") as i64,
                tabs: e
                    .r
                    .v
                    .get("tabs")
                    .cloned()
                    .and_then(|t| serde_json::from_value(t).ok())
                    .unwrap_or_default(),
            })
            .collect()
    }

    pub(crate) fn peer(&self, id: &str) -> Option<Peer> {
        self.lock().store.peers.iter().find(|p| p.id == id).cloned()
    }

    pub(crate) fn all_peers(&self) -> Vec<Peer> {
        self.lock().store.peers.clone()
    }

    pub(crate) fn has_peers(&self) -> bool {
        !self.lock().store.peers.is_empty()
    }

    pub(crate) fn add_peer(&self, mut peer: Peer) -> Result<()> {
        peer.name = clip(&peer.name, MAX_NAME).into();
        peer.kind = clip(&peer.kind, MAX_NAME).into();
        let mut state = self.lock();
        state.store.peers.retain(|p| p.id != peer.id);
        // Pairing again starts over: nothing is deleted by the first exchange.
        if state.replica.peers.remove(&peer.id).is_some() {
            files::save(&self.dir, REPLICA, &state.replica)?;
        }
        state.store.peers.push(peer);
        files::save(&self.dir, PEERS, &state.store)
    }

    pub(crate) fn update_peer(&self, id: &str, change: impl FnOnce(&mut Peer)) -> Result<()> {
        let mut state = self.lock();
        let peer = state.store.peers.iter_mut().find(|p| p.id == id);
        change(peer.context("not paired")?);
        files::save(&self.dir, PEERS, &state.store)
    }

    /// Unpair. Use [`crate::Service::forget`], which also closes the connection.
    pub(crate) fn forget(&self, id: &str) -> Result<()> {
        let mut state = self.lock();
        state.store.peers.retain(|p| p.id != id);
        files::save(&self.dir, PEERS, &state.store)?;
        if state.store.peers.is_empty() {
            // Sync is off: what piles up until it is paired again is unknown,
            // so nothing remembered now may count later.
            state.replica = new_replica()?;
        } else {
            state.replica.peers.remove(id);
            state.replica.remove(TABS, id);
        }
        files::save(&self.dir, REPLICA, &state.replica)
    }

    pub(crate) fn port(&self) -> u16 {
        self.lock().store.port
    }

    pub(crate) fn set_port(&self, port: u16) -> Result<()> {
        let mut state = self.lock();
        if state.store.port == port {
            return Ok(());
        }
        state.store.port = port;
        files::save(&self.dir, PEERS, &state.store)
    }

    /// A code is about to be shown. If this replica is new, its items win over
    /// those of the device that joins.
    pub(crate) fn expect_pairing(&self) {
        let mut state = self.lock();
        if !state.replica.merged && state.replica.entries.is_empty() {
            state.replica.base = 2;
        }
    }

    /// Scan, merge what a peer sent, apply, save: all under one lock and in
    /// this order, so that dying at any point loses nothing.
    pub(crate) fn step(&self, host: &dyn Host, incoming: Option<Incoming>) -> Result<Step> {
        let me = self.identity()?.id().to_string();
        let mut state = self.lock();
        if state.store.peers.is_empty() {
            ensure!(incoming.is_none(), "not paired");
            return Ok(Step::default());
        }
        let want = state.store.collections;
        let instance = host.instance().context("reading the database id")?;
        if state.replica.instance.as_ref() != Some(&instance) {
            if state.replica.instance.is_some() {
                // Another database than the replica describes: start as new, or
                // its missing rows would be deleted on every device.
                tracing::info!("sync: new database, starting a new replica");
                state.replica = new_replica()?;
            }
            state.replica.instance = Some(instance);
            files::save(&self.dir, REPLICA, &state.replica)?;
        }
        if let Some(i) = &incoming {
            ensure!(i.epoch == state.replica.epoch, "the replica was reset");
            ensure!(i.generation == state.generation, "the collections changed");
            ensure!(
                state.store.peers.iter().any(|p| p.id == i.peer),
                "not paired"
            );
        }
        let local = host.local(want).context("reading local data")?;
        if !state.replica.merged && want.bookmarks && !self.dir.join(BEFORE).exists() {
            files::save(&self.dir, BEFORE, &local.bookmarks)?;
        }

        let ctx = Ctx {
            me: &me,
            now: self.now(),
            want,
        };
        let device = Device {
            name: &self.name,
            kind: &self.kind,
        };
        let mut next = state.replica.clone();
        let scanned = scan::scan(&mut next, ctx, &device, want, local);
        let mut step = Step::default();
        if let Some(i) = incoming {
            let peer = next.peers.entry(i.peer.into()).or_default();
            ensure!(peer.epoch == i.peer_epoch, "the peer's replica changed");
            let first = !peer.done;
            next.merge(ctx, i.records, (i.peer, i.peer_epoch), first);
            let peer = next.peers.entry(i.peer.into()).or_default();
            peer.seq = i.upto;
            peer.last_sync = ctx.now;
            if !i.more {
                peer.done = true;
                step.first_merge = !next.merged;
                next.merged = true;
            }
        }
        next.purge(ctx.now);
        let changes = scan::plan(&next, ctx, &scanned);
        if !changes.is_empty() {
            host.apply(&changes).context("applying changes")?;
        }
        scan::applied(&mut next, &scanned, &changes);
        step.changed = next.seq != state.replica.seq;
        if next.entries != state.replica.entries
            || next.peers != state.replica.peers
            || next.merged != state.replica.merged
            || next.clock != state.replica.clock
            || next.history_resumed != state.replica.history_resumed
        {
            files::save(&self.dir, REPLICA, &next)?;
        }
        state.replica = next;

        let pages: Vec<_> = state
            .replica
            .pages_for(&me)
            .into_iter()
            .filter(|(id, _)| !state.delivering.contains(id))
            .collect();
        state
            .delivering
            .extend(pages.iter().map(|(id, _)| id.clone()));
        drop(state);
        if !pages.is_empty() {
            let (ids, pages): (Vec<String>, Vec<SentPage>) = pages.into_iter().unzip();
            // Shown first, marked after: dying between shows a page twice
            // rather than never.
            host.received(pages);
            let mut state = self.lock();
            let ctx = Ctx {
                me: &me,
                now: self.now(),
                want,
            };
            for id in &ids {
                state.delivering.remove(id);
                if state.replica.get(SENT, id).is_some() {
                    state.replica.delete(ctx, SENT, id);
                }
            }
            files::save(&self.dir, REPLICA, &state.replica)?;
            step.changed = true;
        }
        Ok(step)
    }

    /// What we tell `peer` in our hello: our epoch and what we have of it.
    pub(crate) fn have(&self, peer: &str) -> (String, PeerState) {
        let state = self.lock();
        let have = state.replica.peers.get(peer).cloned().unwrap_or_default();
        (state.replica.epoch.clone(), have)
    }

    /// Take the peer's hello. Returns the number to send newer records than.
    pub(crate) fn peer_hello(
        &self,
        peer: &str,
        epoch: &str,
        peer_epoch: &str,
        have: (&str, u64),
    ) -> Result<u64> {
        ensure!(valid_id(peer_epoch), "bad epoch");
        let mut state = self.lock();
        ensure!(state.replica.epoch == epoch, "the replica was reset");
        let seen = state.replica.peers.entry(peer.into()).or_default();
        if seen.epoch != peer_epoch {
            *seen = PeerState {
                epoch: peer_epoch.into(),
                ..PeerState::default()
            };
            files::save(&self.dir, REPLICA, &state.replica)?;
        }
        let known = have.0 == state.replica.epoch && have.1 <= state.replica.seq;
        let after = if known { have.1 } else { 0 };
        if after == 0 && state.replica.forget_source(peer) {
            files::save(&self.dir, REPLICA, &state.replica)?;
        }
        Ok(after)
    }

    pub(crate) fn batch(
        &self,
        peer: &str,
        epoch: &str,
        peer_epoch: &str,
        after: u64,
    ) -> Result<(Vec<Record>, u64, bool)> {
        let state = self.lock();
        ensure!(state.replica.epoch == epoch, "the replica was reset");
        ensure!(state.store.peers.iter().any(|p| p.id == peer), "not paired");
        let history = state.store.collections.history;
        Ok(state.replica.batch((peer, peer_epoch), after, history))
    }

    pub(crate) fn send_page(&self, to: &str, url: &str, title: &str) -> Result<()> {
        if !web_url(url) {
            bail!("only web pages can be sent");
        }
        let me = self.identity()?.id().to_string();
        let id = b64(&random::<16>()?);
        let mut state = self.lock();
        let known =
            state.store.peers.iter().any(|p| p.id == to) || state.replica.get(TABS, to).is_some();
        ensure!(known && to != me, "unknown device");
        let ctx = Ctx {
            me: &me,
            now: self.now(),
            want: state.store.collections,
        };
        let value = json!({"to": to, "from": me, "url": url,
                           "title": clip(title, MAX_TITLE), "at": ctx.now});
        state.replica.write(ctx, SENT, &id, value, None);
        files::save(&self.dir, REPLICA, &state.replica)
    }

    #[cfg(test)]
    pub(crate) fn replica(&self) -> Replica {
        self.lock().replica.clone()
    }
}
