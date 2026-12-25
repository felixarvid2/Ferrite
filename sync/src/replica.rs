//! Every record a device knows, and what it has exchanged with each peer.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::data::{Collections, SentPage};
use crate::record::*;

/// Upper bounds, so that no peer can fill the disk or the memory.
const MAX_RECORDS: usize = 200_000;
const MAX_UNKNOWN: usize = 10_000;
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// One `changes` message.
pub(crate) const BATCH_RECORDS: usize = 500;
pub(crate) const BATCH_BYTES: usize = 1024 * 1024;

pub(crate) type Key = (String, String);

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub(crate) struct Entry {
    pub r: Record,
    /// Local order of storing; peers ask for what is newer than a number.
    pub seq: u64,
    /// The local database has this item. Only such an item can be seen as
    /// deleted when it is missing, whatever the reason it might never have
    /// arrived there.
    #[serde(default)]
    pub here: bool,
    /// The peer (and its epoch) it came from, which need not get it back.
    #[serde(default)]
    pub src: Option<(String, String)>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub(crate) struct PeerState {
    /// The peer's replica epoch and the last of its numbers received.
    pub epoch: String,
    pub seq: u64,
    /// A whole exchange has completed; until then nothing it says deletes.
    pub done: bool,
    /// When data last arrived, milliseconds.
    pub last_sync: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub(crate) struct Replica {
    pub epoch: String,
    /// The database this replica describes.
    pub instance: Option<String>,
    pub seq: u64,
    pub clock: u64,
    /// The stamp of items found in the database before the first merge: so old
    /// that whatever the other devices already agree on wins.
    pub base: u64,
    /// A first merge has completed; missing rows are deletions from now on.
    pub merged: bool,
    #[serde(with = "entries")]
    pub entries: BTreeMap<Key, Entry>,
    pub peers: BTreeMap<String, PeerState>,
    /// History was switched on again and the database not looked at since.
    #[serde(default)]
    pub history_resumed: bool,
}

mod entries {
    use super::{Entry, Key};
    use serde::{Deserialize, Deserializer, Serializer};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer>(m: &BTreeMap<Key, Entry>, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(m.values())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<Key, Entry>, D::Error> {
        let list = Vec::<Entry>::deserialize(d)?;
        Ok(list.into_iter().map(|e| (e.r.key(), e)).collect())
    }
}

/// Who is writing, and when.
#[derive(Clone, Copy)]
pub(crate) struct Ctx<'a> {
    pub me: &'a str,
    pub now: u64,
    pub want: Collections,
}

impl Replica {
    pub fn new(epoch: String) -> Replica {
        Replica {
            epoch,
            instance: None,
            seq: 0,
            clock: 0,
            base: 1,
            merged: false,
            entries: BTreeMap::new(),
            peers: BTreeMap::new(),
            history_resumed: false,
        }
    }

    pub fn get(&self, c: &str, id: &str) -> Option<&Entry> {
        self.entries.get(&(c.to_string(), id.to_string()))
    }

    /// The entries of one collection.
    pub fn collection<'a>(&'a self, c: &'a str) -> impl Iterator<Item = (&'a String, &'a Entry)> {
        self.entries
            .range((c.to_string(), String::new())..)
            .take_while(move |(k, _)| k.0 == c)
            .map(|(k, e)| (&k.1, e))
    }

    pub fn set_here(&mut self, c: &str, id: &str, here: bool) {
        if let Some(e) = self.entries.get_mut(&(c.to_string(), id.to_string())) {
            e.here = here;
        }
    }

    pub fn remove(&mut self, c: &str, id: &str) {
        self.entries.remove(&(c.to_string(), id.to_string()));
    }

    fn put(&mut self, now: u64, r: Record, here: bool, src: Option<(String, String)>) {
        // Never below the clock: if this file is put back from a backup, what
        // is stored afterwards must still be above what peers have had.
        self.seq = now.max(self.seq.saturating_add(1));
        let seq = self.seq;
        self.entries.insert(r.key(), Entry { r, seq, here, src });
    }

    /// A change made on this device. `value` is laid over the old value so
    /// that keys written by a newer version survive. `stamp` is used for items
    /// found before the first merge; otherwise the clock gives the time.
    pub fn write(&mut self, ctx: Ctx, c: &str, id: &str, value: Value, stamp: Option<u64>) {
        self.write_above(ctx, c, id, value, stamp, 0);
    }

    /// [`Replica::write`] with a stamp of at least `floor`, unless one is given.
    fn write_above(
        &mut self,
        ctx: Ctx,
        c: &str,
        id: &str,
        value: Value,
        stamp: Option<u64>,
        floor: u64,
    ) {
        let old = self.get(c, id);
        let (here, extra, mut v, above) = match old {
            Some(e) => (
                e.here,
                e.r.extra.clone(),
                e.r.v.clone(),
                floor.max(e.r.t.saturating_add(1)),
            ),
            None => (false, Map::new(), Value::Null, floor),
        };
        match (&mut v, value) {
            (Value::Object(old), Value::Object(new)) => old.extend(new),
            (v, new) => *v = new,
        }
        let t = match stamp {
            Some(t) => t,
            // Newer than what it replaces, even if that came from a device
            // whose clock is ahead of the one kept here.
            None => tick(&mut self.clock, ctx.now).max(above),
        };
        let r = Record {
            c: c.into(),
            id: id.into(),
            v,
            t,
            d: ctx.me.into(),
            extra,
        };
        self.put(ctx.now, r, here, None);
    }

    pub fn delete(&mut self, ctx: Ctx, c: &str, id: &str) {
        self.write(ctx, c, id, Value::Null, None);
        self.set_here(c, id, false);
    }

    /// Take over what a peer sent. `first` is set until a whole exchange with
    /// that peer has completed.
    pub fn merge(&mut self, ctx: Ctx, records: Vec<Record>, src: (&str, &str), first: bool) {
        let mut unknown = self.entries.keys().filter(|k| !known(&k.0)).count();
        let mut bytes: usize = self.entries.values().map(|e| weight(&e.r)).sum();
        for r in records {
            if !valid(&r, ctx.now) {
                tracing::warn!("sync: refused a record in {:?}", clip(&r.c, 32));
                continue;
            }
            // Switched off: not received. Deletions are still noted.
            if !r.deleted() && !wanted(&ctx, &r.c, &r.id) {
                continue;
            }
            let old = self.entries.get(&r.key());
            let old_weight = old.map_or(0, |e| weight(&e.r));
            match old {
                Some(e) if compare(&r, &e.r) != Ordering::Greater => continue,
                Some(e)
                    if first
                        && r.deleted()
                        && !e.r.deleted()
                        && e.here
                        && matches!(r.c.as_str(), BOOKMARKS | HISTORY) =>
                {
                    // The first exchange merges, it never deletes: keep ours
                    // and make it newer than their deletion.
                    let v = e.r.v.clone();
                    self.clock = self.clock.max(follow(r.t, ctx.now));
                    self.write_above(ctx, &r.c, &r.id, v, None, r.t.saturating_add(1));
                    continue;
                }
                _ => {}
            }
            let new_weight = weight(&r);
            // Shrinking is always possible, or nothing could be deleted.
            let full = new_weight > old_weight && bytes - old_weight + new_weight > MAX_BYTES;
            let extra = old.is_none() && !known(&r.c);
            if old.is_none() && expired(&r, ctx.now) {
                continue;
            }
            if full
                || (old.is_none()
                    && (self.entries.len() >= MAX_RECORDS || (extra && unknown >= MAX_UNKNOWN)))
            {
                tracing::warn!("sync: replica is full, record dropped");
                continue;
            }
            unknown += usize::from(extra);
            bytes = bytes - old_weight + new_weight;
            let here = old.is_some_and(|e| e.here);
            self.clock = self.clock.max(follow(r.t, ctx.now));
            self.put(ctx.now, r, here, Some((src.0.into(), src.1.into())));
        }
    }

    /// Remove what a switched-off collection must not keep. Deletions stay.
    /// `me` is this device, whose own tab record is handled by the scan.
    pub fn drop_unwanted(&mut self, me: &str, want: Collections) -> bool {
        let ctx = Ctx { me, now: 0, want };
        let before = self.entries.len();
        self.entries
            .retain(|k, e| e.r.deleted() || wanted(&ctx, &k.0, &k.1));
        self.entries.len() != before
    }

    /// A collection was switched on again: ask every peer for everything, and
    /// send the history deletions it missed meanwhile.
    pub fn refetch(&mut self, now: u64, history: bool) {
        for peer in self.peers.values_mut() {
            peer.seq = 0;
        }
        if !history {
            return;
        }
        self.history_resumed = true;
        let tombstones: Vec<Key> = self
            .collection(HISTORY)
            .filter(|(_, e)| e.r.deleted())
            .map(|(id, _)| (HISTORY.to_string(), id.clone()))
            .collect();
        for key in tombstones {
            if let Some(e) = self.entries.get(&key) {
                let (r, here, src) = (e.r.clone(), e.here, e.src.clone());
                self.put(now, r, here, src);
            }
        }
    }

    /// `peer` asks for everything: also send what came from it, which it may
    /// have thrown away.
    pub fn forget_source(&mut self, peer: &str) -> bool {
        let mut any = false;
        for e in self.entries.values_mut() {
            if e.src.as_ref().is_some_and(|s| s.0 == peer) {
                e.src = None;
                any = true;
            }
        }
        any
    }

    /// Forget old deletions, pages nobody fetched and history past its age or
    /// count. None of these become deletions elsewhere.
    pub fn purge(&mut self, now: u64) {
        self.entries.retain(|_, e| !expired(&e.r, now));
        let mut history: Vec<(u64, Key)> = self
            .collection(HISTORY)
            .filter(|(_, e)| !e.r.deleted())
            .map(|(id, e)| (e.r.u64("last"), (HISTORY.to_string(), id.clone())))
            .collect();
        if history.len() > HISTORY_MAX {
            history.sort();
            let extra = history.len() - HISTORY_MAX;
            for (_, key) in history.into_iter().take(extra) {
                self.entries.remove(&key);
            }
        }
    }

    /// What `peer` has not had yet, oldest first: `(records, up to which
    /// number, whether more follows)`. History is left out unless `history`.
    pub fn batch(&self, peer: (&str, &str), after: u64, history: bool) -> (Vec<Record>, u64, bool) {
        let mut pending: Vec<&Entry> = self
            .entries
            .values()
            .filter(|e| e.seq > after)
            .filter(|e| history || e.r.c != HISTORY)
            .filter(|e| {
                e.src
                    .as_ref()
                    .is_none_or(|(p, ep)| p != peer.0 || ep != peer.1)
            })
            .collect();
        pending.sort_by_key(|e| e.seq);
        let mut out = Vec::new();
        let mut size = 0;
        let mut upto = after;
        for e in &pending {
            let w = weight(&e.r);
            if out.len() >= BATCH_RECORDS || (!out.is_empty() && size + w > BATCH_BYTES) {
                return (out, upto, true);
            }
            size += w;
            upto = e.seq;
            out.push(e.r.clone());
        }
        (out, self.seq, false)
    }

    /// Pages sent to this device and not yet shown: `(record id, page)`.
    pub fn pages_for(&self, me: &str) -> Vec<(String, SentPage)> {
        self.collection(SENT)
            .filter(|(_, e)| !e.r.deleted() && e.r.str("to") == me)
            .map(|(id, e)| {
                let page = SentPage {
                    from: e.r.str("from").into(),
                    url: e.r.str("url").into(),
                    title: e.r.str("title").into(),
                    at: e.r.u64("at") as i64,
                };
                (id.clone(), page)
            })
            .collect()
    }
}

fn known(c: &str) -> bool {
    matches!(c, BOOKMARKS | HISTORY | TABS | SETTINGS | SENT)
}

fn expired(r: &Record, now: u64) -> bool {
    let old = |ms: u64| ms.saturating_add(TOMBSTONE_AGE_MS) < now;
    if r.deleted() {
        return old(ms_of(r.t));
    }
    match r.c.as_str() {
        SENT => old(r.u64("at")),
        HISTORY => r.u64("last").saturating_add(HISTORY_AGE_MS) < now,
        _ => false,
    }
}

/// May a live record be kept here? History and the tabs of others are not when
/// switched off; bookmarks and settings are relayed.
fn wanted(ctx: &Ctx, c: &str, id: &str) -> bool {
    match c {
        HISTORY => ctx.want.history,
        TABS => ctx.want.tabs || id == ctx.me,
        _ => true,
    }
}

/// Roughly the bytes a record takes in a message.
fn weight(r: &Record) -> usize {
    fn value(v: &Value) -> usize {
        match v {
            Value::String(s) => s.len() + 3,
            Value::Array(a) => a.iter().map(value).sum::<usize>() + 2,
            Value::Object(o) => map(o),
            _ => 12,
        }
    }
    fn map(o: &Map<String, Value>) -> usize {
        o.iter().map(|(k, v)| k.len() + 4 + value(v)).sum::<usize>() + 2
    }
    r.c.len() + r.id.len() + r.d.len() + 50 + value(&r.v) + map(&r.extra)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(i: usize, size: usize, t: u64) -> Record {
        Record {
            c: "new_thing".into(),
            id: format!("r{i}"),
            v: if size == 0 {
                Value::Null
            } else {
                json!("x".repeat(size))
            },
            t: hlc(t),
            d: "peer".into(),
            extra: Map::new(),
        }
    }

    #[test]
    fn the_size_limit_counts_replaced_records() {
        let ctx = Ctx {
            me: "me",
            now: 1_800_000_000_000,
            want: Collections::default(),
        };
        let mut replica = Replica::new("e".into());
        let merge = |replica: &mut Replica, r| replica.merge(ctx, vec![r], ("p", "e"), false);
        let bytes = |replica: &Replica| {
            let sizes = replica.entries.values().map(|e| weight(&e.r));
            sizes.sum::<usize>()
        };
        // Small ones first, then fill up with large ones.
        for i in 0..5 {
            merge(&mut replica, record(i, 10, 1));
        }
        for i in 5..600 {
            merge(&mut replica, record(i, 60_000, 1));
        }
        assert!(bytes(&replica) <= MAX_BYTES && bytes(&replica) > MAX_BYTES - 61_000);
        let count = replica.entries.len();
        assert!(count < 600);
        // Growing by replacing is refused too.
        for i in 0..5 {
            merge(&mut replica, record(i, 60_000, 2));
        }
        assert!(bytes(&replica) <= MAX_BYTES);
        assert_eq!(replica.get("new_thing", "r4").unwrap().r.t, hlc(1));
        // Shrinking is not, and makes room.
        merge(&mut replica, record(5, 0, ctx.now));
        assert!(replica.get("new_thing", "r5").unwrap().r.deleted());
        merge(&mut replica, record(4, 30_000, 2));
        assert_eq!(replica.get("new_thing", "r4").unwrap().r.t, hlc(2));
        assert_eq!(replica.entries.len(), count);
        assert!(bytes(&replica) <= MAX_BYTES);
    }
}
