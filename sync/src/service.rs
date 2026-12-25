//! The threads: listening, connecting, and one session per connection.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, ensure, Context, Result};
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};

use crate::engine::{b64, key32, random, Engine, Incoming, Peer, PeerInfo};
use crate::wire::{self, Have, Msg};
use crate::{net, Collections, DeviceTabs, Host, Status};

pub const DEFAULT_PORT: u16 = 47653;

/// Incoming connections that have not proven a paired key yet.
const MAX_UNPROVEN: usize = 8;
const MAX_UNPROVEN_PER_ADDRESS: usize = 3;
/// Incoming connections of paired devices.
const MAX_PROVEN: usize = 16;
/// Short, so that `stop` never waits long for a connect in progress.
const CONNECT: Duration = Duration::from_millis(800);
const WRITE: Duration = Duration::from_secs(30);
const DEBOUNCE: Duration = Duration::from_secs(2);
/// A stream of changes is still sent this often.
const DEBOUNCE_MAX: Duration = Duration::from_secs(10);
const BACKOFF_MAX: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Options {
    /// TCP and UDP port; another one is taken if it is busy.
    pub port: u16,
    /// Whether this device can be connected to (computers, not phones).
    pub listen: bool,
    /// For tests: accept and offer loopback addresses.
    pub loopback: bool,
    /// Where to send discovery queries instead of broadcasting.
    pub discovery: Vec<SocketAddr>,
    /// Time allowed for a whole handshake.
    pub handshake: Duration,
    /// How long a pairing code is valid.
    pub code_ttl: Duration,
    /// Time between pings; a connection silent for three of them is closed.
    pub ping: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            port: DEFAULT_PORT,
            listen: true,
            loopback: false,
            discovery: Vec::new(),
            handshake: Duration::from_secs(10),
            code_ttl: Duration::from_secs(300),
            ping: Duration::from_secs(30),
        }
    }
}

/// What to show as a QR code (and as text to copy).
#[derive(Debug, Clone)]
pub struct PairingCode {
    pub text: String,
    pub expires: SystemTime,
}

struct Code {
    secret: [u8; 32],
    expires: Instant,
    /// Its device is being stored.
    used: bool,
}

enum Cmd {
    /// There may be something new to send.
    Wake,
    /// Their changes are applied and saved.
    Confirm(u64),
    /// They applied ours.
    Confirmed(u64),
    Stop,
}

/// Our replica's epoch and the engine's generation when a hello was sent.
struct Tied {
    epoch: String,
    generation: u64,
}

struct Conn {
    stream: TcpStream,
    incoming: bool,
    /// Where it comes from.
    addr: IpAddr,
    /// The other side has proven a paired key (or the code's secret).
    proven: bool,
    /// Set once the peer is known.
    peer: Option<String>,
    cmd: Option<mpsc::Sender<Cmd>>,
}

struct Listener {
    port: u16,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Listener {
    fn close(self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the blocked accept.
        let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), CONNECT);
        for t in self.threads {
            let _ = t.join();
        }
    }
}

#[derive(Default)]
struct Ctl {
    stop: bool,
    code: Option<Code>,
    conns: HashMap<u64, Conn>,
    next_conn: u64,
    listener: Option<Listener>,
    threads: Vec<JoinHandle<()>>,
    /// Peers with a connector thread.
    connectors: HashSet<String>,
    /// First and latest unhandled local change.
    dirty: Option<(Instant, Instant)>,
    /// Counts requests to try again now.
    retry: u64,
}

/// May one more incoming connection from `addr` be taken? `unproven` are the
/// addresses of those that have not proven a key.
fn admit(unproven: impl Iterator<Item = IpAddr>, addr: IpAddr) -> bool {
    let (mut all, mut same) = (0, 0);
    for a in unproven {
        all += 1;
        same += usize::from(a == addr);
    }
    all < MAX_UNPROVEN && same < MAX_UNPROVEN_PER_ADDRESS
}

struct Inner {
    engine: Arc<Engine>,
    host: Arc<dyn Host>,
    opts: Options,
    ctl: Mutex<Ctl>,
    /// Held while deciding whether to listen, so that a code shown meanwhile
    /// does not lose its listener.
    listening: Mutex<()>,
    changed: Condvar,
    /// Reconnects and queries already answered.
    handshakes: Mutex<net::Seen>,
    queries: Mutex<net::Seen>,
}

/// Sync while the application runs. Dropping it stops it. Do not call `stop`
/// or `forget` from inside a [`Host`] callback.
pub struct Service {
    inner: Arc<Inner>,
}

impl Service {
    pub fn start(engine: Arc<Engine>, host: Arc<dyn Host>, opts: Options) -> Result<Service> {
        let inner = Arc::new(Inner {
            engine,
            host,
            opts,
            ctl: Mutex::default(),
            listening: Mutex::default(),
            changed: Condvar::new(),
            handshakes: Mutex::default(),
            queries: Mutex::default(),
        });
        // Look once at start for what changed while we were not running.
        if inner.engine.has_peers() {
            let now = Instant::now();
            inner.ctl().dirty = Some((now - DEBOUNCE_MAX, now - DEBOUNCE));
        }
        let manager = inner.clone();
        inner.spawn("sync", move || manager.manage())?;
        Ok(Service { inner })
    }

    /// Show a code that pairs one device with this one.
    pub fn start_pairing(&self) -> Result<PairingCode> {
        let inner = &self.inner;
        ensure!(inner.opts.listen, "this device cannot be connected to");
        let identity = inner.engine.identity()?;
        inner.engine.expect_pairing();
        let secret = random::<32>()?;
        let ttl = inner.opts.code_ttl;
        let _listening = inner.listening();
        let port = inner.ensure_listener()?;
        let addrs: Vec<String> = net::lan_addrs(inner.opts.loopback)
            .into_iter()
            .map(|ip| format!("{ip}:{port}"))
            .collect();
        ensure!(!addrs.is_empty(), "no home network found");
        let text = format!(
            "ferrite-sync:1?k={}&s={}&a={}&n={}",
            identity.id(),
            b64(&secret),
            addrs.join(","),
            utf8_percent_encode(inner.engine.name(), NON_ALPHANUMERIC),
        );
        inner.ctl().code = Some(Code {
            secret,
            expires: Instant::now() + ttl,
            used: false,
        });
        inner.changed.notify_all();
        Ok(PairingCode {
            text,
            expires: SystemTime::now() + ttl,
        })
    }

    pub fn cancel_pairing(&self) {
        self.inner.ctl().code = None;
        self.inner.changed.notify_all();
    }

    /// Pair with the device that shows `code`. Blocks for a few seconds at most
    /// per address in the code.
    pub fn pair(&self, code: &str) -> Result<PeerInfo> {
        self.inner.pair(code)
    }

    /// Look for local changes, send them, and reconnect without waiting.
    pub fn sync_now(&self) {
        let mut ctl = self.inner.ctl();
        let now = Instant::now();
        ctl.dirty = Some((now - DEBOUNCE_MAX, now - DEBOUNCE));
        ctl.retry += 1;
        drop(ctl);
        self.inner.changed.notify_all();
    }

    /// Choose which collections take part.
    pub fn set_collections(&self, collections: Collections) -> Result<()> {
        if self.inner.engine.set_collections(collections)? {
            // What was switched on again is asked for in a new hello.
            self.inner.close(|c| c.peer.is_some());
            self.sync_now();
        } else {
            self.local_changed();
        }
        Ok(())
    }

    /// The application's data changed (bookmarks, history, settings or tabs).
    pub fn local_changed(&self) {
        let mut ctl = self.inner.ctl();
        let now = Instant::now();
        let first = ctl.dirty.map_or(now, |d| d.0);
        ctl.dirty = Some((first, now));
        drop(ctl);
        self.inner.changed.notify_all();
    }

    /// Send a page to a device; it arrives now or when the device next connects.
    pub fn send_page(&self, to: &str, url: &str, title: &str) -> Result<()> {
        self.inner.engine.send_page(to, url, title)?;
        self.inner.wake();
        self.inner.ctl().retry += 1;
        self.inner.changed.notify_all();
        Ok(())
    }

    pub fn peers(&self) -> Vec<PeerInfo> {
        let mut peers = self.inner.engine.peers();
        let ctl = self.inner.ctl();
        for p in &mut peers {
            p.connected = ctl.conns.values().any(|c| c.peer.as_ref() == Some(&p.id));
        }
        peers
    }

    pub fn devices_tabs(&self) -> Vec<DeviceTabs> {
        self.inner.engine.devices_tabs()
    }

    /// Unpair a device and close its connection at once.
    pub fn forget(&self, peer: &str) -> Result<()> {
        // Cut first: nothing more from it is read after this.
        self.inner.close(|c| c.peer.as_deref() == Some(peer));
        let result = self.inner.engine.forget(peer);
        self.inner.close(|c| c.peer.as_deref() == Some(peer));
        self.inner.changed.notify_all();
        result
    }

    /// The port being listened on, if any.
    pub fn port(&self) -> Option<u16> {
        self.inner.ctl().listener.as_ref().map(|l| l.port)
    }

    /// Close everything and end all threads.
    pub fn stop(&self) {
        let inner = &self.inner;
        let listener = {
            let mut ctl = inner.ctl();
            ctl.stop = true;
            ctl.listener.take()
        };
        inner.close(|_| true);
        inner.changed.notify_all();
        if let Some(l) = listener {
            l.close();
        }
        loop {
            let threads = std::mem::take(&mut inner.ctl().threads);
            if threads.is_empty() {
                return;
            }
            for t in threads {
                if t.thread().id() != thread::current().id() {
                    let _ = t.join();
                }
            }
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    fn ctl(&self) -> MutexGuard<'_, Ctl> {
        self.ctl.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stopping(&self) -> bool {
        self.ctl().stop
    }

    fn spawn(&self, name: &str, f: impl FnOnce() + Send + 'static) -> Result<()> {
        let handle = thread::Builder::new().name(name.into()).spawn(f)?;
        let mut ctl = self.ctl();
        ctl.threads.retain(|t| !t.is_finished());
        ctl.threads.push(handle);
        Ok(())
    }

    fn status(&self, status: Status) {
        self.host.status(status);
    }

    fn error(&self, what: &str, e: anyhow::Error) {
        tracing::warn!("sync: {what}: {e:#}");
        self.status(Status::Error(format!("{what}: {e:#}")));
    }

    fn close(&self, which: impl Fn(&Conn) -> bool) {
        for c in self.ctl().conns.values().filter(|c| which(c)) {
            if let Some(cmd) = &c.cmd {
                let _ = cmd.send(Cmd::Stop);
            }
            let _ = c.stream.shutdown(Shutdown::Both);
        }
    }

    /// Tell every session to look for something to send.
    fn wake(&self) {
        for c in self.ctl().conns.values() {
            if let Some(cmd) = &c.cmd {
                let _ = cmd.send(Cmd::Wake);
            }
        }
    }

    /// The thread that starts and stops the others and gathers local changes.
    fn manage(self: Arc<Self>) {
        loop {
            let scan = {
                let mut ctl = self.ctl();
                if ctl.stop {
                    return;
                }
                let now = Instant::now();
                if ctl.code.as_ref().is_some_and(|c| c.expires <= now) {
                    ctl.code = None;
                }
                let due = ctl.dirty.is_some_and(|(first, last)| {
                    now >= last + DEBOUNCE || now >= first + DEBOUNCE_MAX
                });
                if due {
                    ctl.dirty = None;
                }
                due
            };
            let peers = self.update_listener();
            if scan {
                match self.engine.step(&*self.host, None) {
                    Ok(step) if step.changed => self.wake(),
                    Ok(_) => {}
                    Err(e) => self.error("reading local data", e),
                }
            }
            for peer in peers.iter().filter(|p| p.connect) {
                self.start_connector(&peer.id);
            }
            let ctl = self.ctl();
            if ctl.stop {
                return;
            }
            let wait = ctl
                .dirty
                .map_or(Duration::from_millis(500), |(first, last)| {
                    (last + DEBOUNCE)
                        .min(first + DEBOUNCE_MAX)
                        .saturating_duration_since(Instant::now())
                        .clamp(Duration::from_millis(10), Duration::from_millis(500))
                });
            drop(self.changed.wait_timeout(ctl, wait));
        }
    }

    fn listening(&self) -> MutexGuard<'_, ()> {
        self.listening.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Listen only while paired or showing a code. Returns the peers.
    fn update_listener(self: &Arc<Self>) -> Vec<Peer> {
        let _listening = self.listening();
        // The code first: a peer is stored before its code is removed.
        let showing = self.ctl().code.is_some();
        let peers = self.engine.all_peers();
        if self.opts.listen && (showing || !peers.is_empty()) {
            if let Err(e) = self.ensure_listener() {
                self.error("listening", e);
            }
        } else {
            let old = self.ctl().listener.take();
            if let Some(l) = old {
                l.close();
            }
        }
        peers
    }

    /// Start listening if not already; returns the port.
    fn ensure_listener(self: &Arc<Self>) -> Result<u16> {
        let stored = self.engine.port();
        let mut ctl = self.ctl();
        ensure!(!ctl.stop, "stopped");
        if let Some(l) = &ctl.listener {
            return Ok(l.port);
        }
        let first = if stored != 0 { stored } else { self.opts.port };
        let tcp = TcpListener::bind((Ipv4Addr::UNSPECIFIED, first))
            .or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)))
            .context("no port to listen on")?;
        let port = tcp.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();
        let (inner, flag) = (self.clone(), stop.clone());
        threads.push(
            thread::Builder::new()
                .name("sync-accept".into())
                .spawn(move || inner.accept_loop(tcp, &flag))?,
        );
        // Without UDP, peers still connect to the addresses they know.
        match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)) {
            Ok(udp) => {
                udp.set_read_timeout(Some(Duration::from_millis(200)))?;
                let (inner, flag) = (self.clone(), stop.clone());
                threads.push(
                    thread::Builder::new()
                        .name("sync-udp".into())
                        .spawn(move || inner.answer_loop(udp, port, &flag))?,
                );
            }
            Err(e) => tracing::warn!("sync: no UDP port: {e}"),
        }
        ctl.listener = Some(Listener {
            port,
            stop,
            threads,
        });
        drop(ctl);
        self.engine.set_port(port)?;
        Ok(port)
    }

    fn accept_loop(self: Arc<Self>, tcp: TcpListener, stop: &AtomicBool) {
        for stream in tcp.incoming() {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            let Ok(stream) = stream else {
                thread::sleep(Duration::from_millis(100));
                continue;
            };
            let local = stream
                .peer_addr()
                .is_ok_and(|a| net::allowed(a.ip(), self.opts.loopback));
            if !local {
                continue;
            }
            let Some(id) = self.register(&stream, true) else {
                continue;
            };
            let inner = self.clone();
            let spawned = self.spawn("sync-in", move || {
                if let Err(e) = inner.serve(id, stream) {
                    // Strangers and port scans end here; nothing was told to them.
                    tracing::debug!("sync: incoming connection: {e:#}");
                }
                inner.ctl().conns.remove(&id);
            });
            if spawned.is_err() {
                self.ctl().conns.remove(&id);
            }
        }
    }

    fn answer_loop(&self, udp: UdpSocket, port: u16, stop: &AtomicBool) {
        let mut buf = [0; 128];
        while !stop.load(Ordering::SeqCst) {
            let Ok((n, from)) = udp.recv_from(&mut buf) else {
                continue;
            };
            if !net::allowed(from.ip(), self.opts.loopback) {
                continue;
            }
            let keys: Vec<[u8; 32]> = self
                .engine
                .all_peers()
                .iter()
                .filter_map(|p| key32(&p.pair_key).ok())
                .collect();
            let packet = buf.get(..n).unwrap_or_default();
            let now = self.engine.now();
            let reply = {
                let mut seen = self.queries.lock().unwrap_or_else(|e| e.into_inner());
                net::answer(packet, &keys, port, &mut seen, now)
            };
            if let Some(reply) = reply {
                let _ = udp.send_to(&reply, from);
            }
        }
    }

    /// Keep a handle on a connection so that it can be cut. `None` if there are
    /// too many or we are stopping.
    fn register(&self, stream: &TcpStream, incoming: bool) -> Option<u64> {
        stream.set_write_timeout(Some(WRITE)).ok()?;
        let _ = stream.set_nodelay(true);
        let clone = stream.try_clone().ok()?;
        let addr = stream.peer_addr().ok()?.ip();
        let mut ctl = self.ctl();
        let unproven = ctl.conns.values().filter(|c| c.incoming && !c.proven);
        if ctl.stop || (incoming && !admit(unproven.map(|c| c.addr), addr)) {
            return None;
        }
        ctl.next_conn += 1;
        let id = ctl.next_conn;
        ctl.conns.insert(
            id,
            Conn {
                stream: clone,
                incoming,
                addr,
                proven: false,
                peer: None,
                cmd: None,
            },
        );
        Some(id)
    }

    /// Count an incoming connection as one of a paired device's, if there is
    /// room.
    fn proven(&self, conn: u64, peer: &str) -> bool {
        let mut ctl = self.ctl();
        // Those of the same device are replaced by this one.
        let others = ctl.conns.iter().filter(|(&id, c)| {
            id != conn && c.incoming && c.proven && c.peer.as_deref() != Some(peer)
        });
        if others.count() >= MAX_PROVEN {
            return false;
        }
        if let Some(c) = ctl.conns.get_mut(&conn) {
            c.proven = true;
        }
        true
    }

    /// An incoming connection, from the first byte to the last.
    fn serve(self: &Arc<Self>, conn: u64, mut stream: TcpStream) -> Result<()> {
        let deadline = Instant::now() + self.opts.handshake;
        let identity = self.engine.identity()?;
        let secret = {
            let ctl = self.ctl();
            ctl.code
                .as_ref()
                .filter(|c| !c.used && c.expires > Instant::now())
                .map(|c| c.secret)
        };
        let (hs, first) = wire::accept(
            &mut stream,
            &identity.private_key()?,
            secret.as_ref(),
            deadline,
        )?;
        let pairing = first.is_none();
        let claimed = b64(hs.get_remote_static().context("no remote key")?);
        if let Some(first) = first {
            ensure!(self.engine.peer(&claimed).is_some(), "unknown key");
            let now = self.engine.now();
            if !net::in_window(first.sent, now) {
                self.status(Status::ClockSkew(claimed));
                bail!("made more than an hour from now");
            }
            let mut seen = self.handshakes.lock().unwrap_or_else(|e| e.into_inner());
            ensure!(seen.take(first.ephemeral, first.sent, now), "seen before");
        }
        // The first transport message proves the key (and, when pairing, the
        // secret); a replayed handshake cannot produce it.
        let mut channel = wire::respond(&mut stream, hs)?;
        let hello = channel.rx.recv(Some(deadline))?;
        ensure!(matches!(hello, Msg::Hello { .. }), "no hello");
        let remote = b64(&channel.remote);
        ensure!(self.proven(conn, &remote), "too many devices connected");
        if pairing {
            let Msg::Hello { name, kind, .. } = &hello else {
                bail!("no hello");
            };
            // One device per code.
            let taken = match &mut self.ctl().code {
                Some(c) if Some(c.secret) == secret && !c.used && c.expires > Instant::now() => {
                    c.used = true;
                    true
                }
                _ => false,
            };
            ensure!(taken, "the code is no longer valid");
            let stored = net::pair_key(&channel.hash).and_then(|pair_key| {
                self.engine.add_peer(Peer {
                    id: remote.clone(),
                    name: name.clone(),
                    kind: kind.clone(),
                    pair_key: b64(&pair_key),
                    addrs: Vec::new(),
                    connect: false,
                })
            });
            {
                let mut ctl = self.ctl();
                if ctl.code.as_ref().is_some_and(|c| Some(c.secret) == secret) {
                    ctl.code = None;
                }
            }
            stored?;
            self.paired(&remote);
        }
        self.session(conn, &remote, channel, Some(hello))
    }

    fn paired(&self, id: &str) {
        if let Some(info) = self.engine.peers().into_iter().find(|p| p.id == id) {
            self.status(Status::Paired(info));
        }
        self.changed.notify_all();
    }

    fn pair(self: &Arc<Self>, code: &str) -> Result<PeerInfo> {
        let code = parse_code(code)?;
        let identity = self.engine.identity()?;
        let id = b64(&code.key);
        ensure!(id != identity.id(), "this is this device's own code");
        let mut last = anyhow::anyhow!("no usable address in the code");
        let addrs = code
            .addrs
            .iter()
            .filter(|a| net::allowed(a.ip(), self.opts.loopback));
        for &addr in addrs {
            let attempt = (|| {
                let mut stream = TcpStream::connect_timeout(&addr, CONNECT * 3)?;
                let conn = self.register(&stream, false).context("stopped")?;
                let channel = wire::initiate(
                    &mut stream,
                    &identity.private_key()?,
                    &code.key,
                    Some(&code.secret),
                    self.engine.now(),
                    Instant::now() + self.opts.handshake,
                );
                channel
                    .map(|c| (conn, c))
                    .inspect_err(|_| drop(self.ctl().conns.remove(&conn)))
            })();
            let (conn, mut channel) = match attempt {
                Ok(x) => x,
                Err(e) => {
                    last = e.context(format!("connecting to {addr}"));
                    continue;
                }
            };
            // This thread speaks for the connection until the session thread
            // takes over; keeps the connector thread from dialling meanwhile.
            if let Some(c) = self.ctl().conns.get_mut(&conn) {
                c.peer = Some(id.clone());
            }
            let old = self.engine.peer(&id);
            let ready = self
                .engine
                .add_peer(Peer {
                    id: id.clone(),
                    name: code.name.clone(),
                    kind: "computer".into(),
                    pair_key: b64(&net::pair_key(&channel.hash)?),
                    addrs: vec![addr.to_string()],
                    connect: true,
                })
                .and_then(|()| {
                    let tied = self.hello(&id, &mut channel)?;
                    let hello = channel.rx.recv(Some(Instant::now() + self.opts.handshake));
                    let hello = hello.context("the code was refused")?;
                    ensure!(matches!(hello, Msg::Hello { .. }), "the code was refused");
                    Ok((tied, hello))
                });
            let (tied, hello) = match ready {
                Ok(x) => x,
                Err(e) => {
                    self.ctl().conns.remove(&conn);
                    match old {
                        Some(old) => self.engine.add_peer(old)?,
                        None => self.engine.forget(&id)?,
                    }
                    return Err(e);
                }
            };
            if let Msg::Hello { name, kind, .. } = &hello {
                self.engine.update_peer(&id, |p| {
                    p.name = crate::record::clip(name, crate::record::MAX_NAME).into();
                    p.kind = crate::record::clip(kind, crate::record::MAX_NAME).into();
                })?;
            }
            let (inner, peer) = (self.clone(), id.clone());
            self.spawn("sync-out", move || {
                if let Err(e) = inner.run(conn, &peer, channel, tied, hello) {
                    tracing::debug!("sync: connection ended: {e:#}");
                }
                inner.ctl().conns.remove(&conn);
                inner.changed.notify_all();
            })?;
            self.paired(&id);
            return self
                .engine
                .peers()
                .into_iter()
                .find(|p| p.id == id)
                .context("forgotten while pairing");
        }
        Err(last)
    }

    /// Scan, then send our hello. Returns what the session is tied to.
    fn hello(&self, peer: &str, channel: &mut wire::Channel) -> Result<Tied> {
        self.engine.step(&*self.host, None)?;
        // Read before what is asked for: a change in between ends the session.
        let generation = self.engine.generation();
        let (epoch, have) = self.engine.have(peer);
        channel.tx.send(&Msg::Hello {
            proto: wire::PROTO,
            name: self.engine.name().into(),
            kind: self.engine.kind().into(),
            epoch: epoch.clone(),
            have: Have {
                epoch: have.epoch,
                seq: have.seq,
            },
        })?;
        Ok(Tied { epoch, generation })
    }

    /// A session with a proven peer: exchange hellos, then changes.
    fn session(
        self: &Arc<Self>,
        conn: u64,
        peer: &str,
        mut channel: wire::Channel,
        hello: Option<Msg>,
    ) -> Result<()> {
        if let Some(c) = self.ctl().conns.get_mut(&conn) {
            c.peer = Some(peer.into());
        }
        let tied = self.hello(peer, &mut channel)?;
        let hello = match hello {
            Some(h) => h,
            None => channel
                .rx
                .recv(Some(Instant::now() + self.opts.handshake))?,
        };
        self.run(conn, peer, channel, tied, hello)
    }

    fn run(
        self: &Arc<Self>,
        conn: u64,
        peer: &str,
        channel: wire::Channel,
        tied: Tied,
        hello: Msg,
    ) -> Result<()> {
        let Msg::Hello {
            proto,
            epoch: peer_epoch,
            have,
            name,
            kind,
        } = hello
        else {
            bail!("no hello");
        };
        ensure!(proto == wire::PROTO, "unknown protocol version {proto}");
        let Tied { epoch, generation } = tied;
        let cursor = self
            .engine
            .peer_hello(peer, &epoch, &peer_epoch, (&have.epoch, have.seq))?;
        let known = self.engine.peer(peer).context("not paired")?;
        if known.name != name || known.kind != kind {
            self.engine.update_peer(peer, |p| {
                p.name = crate::record::clip(&name, crate::record::MAX_NAME).into();
                p.kind = crate::record::clip(&kind, crate::record::MAX_NAME).into();
            })?;
        }
        let wire::Channel { tx, mut rx, .. } = channel;
        rx.set_idle_timeout(self.opts.ping * 3)?;

        let (cmd, commands) = mpsc::channel();
        {
            let mut ctl = self.ctl();
            // A new connection from a peer replaces the old one.
            for (&id, c) in &ctl.conns {
                if id != conn && c.peer.as_deref() == Some(peer) {
                    let _ = c.stream.shutdown(Shutdown::Both);
                }
            }
            ensure!(!ctl.stop, "stopped");
            let c = ctl.conns.get_mut(&conn).context("closed")?;
            c.peer = Some(peer.into());
            c.cmd = Some(cmd.clone());
        }
        self.status(Status::Connected(peer.into()));

        let writer = {
            let (inner, peer, epoch, peer_epoch) = (
                self.clone(),
                peer.to_string(),
                epoch.clone(),
                peer_epoch.clone(),
            );
            let stream = self
                .ctl()
                .conns
                .get(&conn)
                .context("closed")?
                .stream
                .try_clone()?;
            thread::Builder::new()
                .name("sync-send".into())
                .spawn(move || {
                    let end = inner.write_loop(tx, commands, &peer, &epoch, &peer_epoch, cursor);
                    if let Err(e) = end {
                        tracing::debug!("sync: sending ended: {e:#}");
                    }
                    let _ = stream.shutdown(Shutdown::Both);
                })?
        };
        let ids = (peer, epoch.as_str(), peer_epoch.as_str());
        let end = self.read_loop(&mut rx, &cmd, ids, generation);
        let _ = cmd.send(Cmd::Stop);
        if let Some(c) = self.ctl().conns.get_mut(&conn) {
            let _ = c.stream.shutdown(Shutdown::Both);
            c.cmd = None;
            c.peer = None;
        }
        let _ = writer.join();
        self.status(Status::Disconnected(peer.into()));
        end
    }

    fn read_loop(
        &self,
        rx: &mut wire::Receiver,
        cmd: &mpsc::Sender<Cmd>,
        (peer, epoch, peer_epoch): (&str, &str, &str),
        generation: u64,
    ) -> Result<()> {
        loop {
            match rx.recv(None)? {
                Msg::Changes { records, seq, more } => {
                    ensure!(
                        records.len() <= crate::replica::BATCH_RECORDS,
                        "too many records"
                    );
                    let incoming = Incoming {
                        peer,
                        epoch,
                        peer_epoch,
                        records,
                        upto: seq,
                        more,
                        generation,
                    };
                    let step = self
                        .engine
                        .step(&*self.host, Some(incoming))
                        .inspect_err(|e| {
                            self.status(Status::Error(format!("applying changes: {e:#}")))
                        })?;
                    let _ = cmd.send(Cmd::Confirm(seq));
                    if step.first_merge {
                        // A flat database records its own rows only now.
                        self.engine.step(&*self.host, None)?;
                    }
                    if step.changed || step.first_merge {
                        self.wake();
                    }
                    if !more {
                        self.status(Status::Synced(peer.into()));
                    }
                }
                Msg::Ok { seq } => {
                    let _ = cmd.send(Cmd::Confirmed(seq));
                }
                Msg::Bye => return Ok(()),
                Msg::Hello { .. } => bail!("unexpected hello"),
                Msg::Ping | Msg::Unknown => {}
            }
        }
    }

    /// The only writer of a connection. One `changes` is out at a time.
    fn write_loop(
        &self,
        mut tx: wire::Sender,
        commands: mpsc::Receiver<Cmd>,
        peer: &str,
        epoch: &str,
        peer_epoch: &str,
        mut cursor: u64,
    ) -> Result<()> {
        let mut waiting: Option<u64> = None;
        let mut first = true;
        let mut ping_at = Instant::now() + self.opts.ping;
        loop {
            if waiting.is_none() {
                let (records, seq, more) = self.engine.batch(peer, epoch, peer_epoch, cursor)?;
                // The first is sent even if empty: it completes the exchange.
                if first || !records.is_empty() {
                    tx.send(&Msg::Changes { records, seq, more })?;
                    waiting = Some(seq);
                    first = false;
                } else {
                    cursor = seq;
                }
            }
            match commands.recv_timeout(ping_at.saturating_duration_since(Instant::now())) {
                Ok(Cmd::Wake) => {}
                Ok(Cmd::Confirm(seq)) => tx.send(&Msg::Ok { seq })?,
                Ok(Cmd::Confirmed(seq)) => {
                    ensure!(waiting.take() == Some(seq), "unexpected ok");
                    cursor = seq;
                }
                Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    let _ = tx.send(&Msg::Bye);
                    return Ok(());
                }
                Err(RecvTimeoutError::Timeout) => {
                    tx.send(&Msg::Ping)?;
                    ping_at = Instant::now() + self.opts.ping;
                }
            }
        }
    }

    fn start_connector(self: &Arc<Self>, peer: &str) {
        if !self.ctl().connectors.insert(peer.into()) {
            return;
        }
        let (inner, id) = (self.clone(), peer.to_string());
        let spawned = self.spawn("sync-connect", move || {
            inner.connect_loop(&id);
            inner.ctl().connectors.remove(&id);
        });
        if spawned.is_err() {
            self.ctl().connectors.remove(peer);
        }
    }

    /// Stay connected to `peer`, waiting longer after each failure.
    fn connect_loop(self: &Arc<Self>, peer: &str) {
        let mut backoff = Duration::from_secs(1);
        let mut seen_retry = 0;
        loop {
            let Some(known) = self.engine.peer(peer).filter(|p| p.connect) else {
                return;
            };
            let connected = {
                let ctl = self.ctl();
                if ctl.stop {
                    return;
                }
                seen_retry = seen_retry.max(ctl.retry);
                ctl.conns.values().any(|c| c.peer.as_deref() == Some(peer))
            };
            if connected {
                backoff = Duration::from_secs(1);
            } else {
                let started = Instant::now();
                if let Err(e) = self.connect(&known) {
                    tracing::debug!("sync: {}: {e:#}", known.name);
                }
                if started.elapsed() > Duration::from_secs(30) {
                    backoff = Duration::from_secs(1);
                }
            }
            let until = Instant::now() + backoff;
            let mut ctl = self.ctl();
            loop {
                if ctl.stop || Instant::now() >= until || ctl.retry > seen_retry {
                    break;
                }
                let wait = until
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(500));
                ctl = match self.changed.wait_timeout(ctl, wait) {
                    Ok((g, _)) => g,
                    Err(e) => e.into_inner().0,
                };
                // Also leave when the peer is forgotten.
                let gone = {
                    drop(ctl);
                    let gone = self.engine.peer(peer).is_none();
                    ctl = self.ctl();
                    gone
                };
                if gone {
                    return;
                }
            }
            backoff = if ctl.retry > seen_retry {
                Duration::from_secs(1)
            } else {
                (backoff * 2).min(BACKOFF_MAX)
            };
            seen_retry = ctl.retry;
        }
    }

    /// One attempt: the known addresses, then asking the network.
    fn connect(self: &Arc<Self>, peer: &Peer) -> Result<()> {
        let known: Vec<SocketAddr> = peer
            .addrs
            .iter()
            .filter_map(|a| a.parse().ok())
            .filter(|a: &SocketAddr| net::allowed(a.ip(), self.opts.loopback))
            .collect();
        for &addr in &known {
            if self.stopping() {
                return Ok(());
            }
            match self.connect_to(peer, addr) {
                Ok(()) => return Ok(()),
                Err(e) => tracing::debug!("sync: {addr}: {e:#}"),
            }
        }
        let targets = if self.opts.discovery.is_empty() {
            let mut ports = vec![self.opts.port];
            ports.extend(
                known
                    .iter()
                    .map(SocketAddr::port)
                    .filter(|&p| p != self.opts.port),
            );
            let mut targets = net::broadcast_targets(&ports);
            targets.extend(&known);
            targets
        } else {
            self.opts.discovery.clone()
        };
        let found = net::discover(
            &key32(&peer.pair_key)?,
            &targets,
            Duration::from_secs(1),
            self.opts.loopback,
            self.engine.now(),
            || self.stopping(),
        )?;
        match found {
            Some(addr) => self.connect_to(peer, addr),
            None => bail!("not found on the network"),
        }
    }

    /// Connect and run the session. An error means it never got that far.
    fn connect_to(self: &Arc<Self>, peer: &Peer, addr: SocketAddr) -> Result<()> {
        let identity = self.engine.identity()?;
        let mut stream = TcpStream::connect_timeout(&addr, CONNECT)?;
        let conn = self.register(&stream, false).context("stopped")?;
        let channel = wire::initiate(
            &mut stream,
            &identity.private_key()?,
            &key32(&peer.id)?,
            None,
            self.engine.now(),
            Instant::now() + self.opts.handshake,
        );
        let channel = match channel {
            Ok(c) => c,
            Err(e) => {
                self.ctl().conns.remove(&conn);
                return Err(e);
            }
        };
        self.engine.update_peer(&peer.id, |p| {
            let addr = addr.to_string();
            p.addrs.retain(|a| *a != addr);
            p.addrs.insert(0, addr);
            p.addrs.truncate(4);
        })?;
        if let Err(e) = self.session(conn, &peer.id, channel, None) {
            tracing::debug!("sync: connection ended: {e:#}");
        }
        self.ctl().conns.remove(&conn);
        Ok(())
    }
}

struct ParsedCode {
    key: [u8; 32],
    secret: [u8; 32],
    addrs: Vec<SocketAddr>,
    name: String,
}

fn parse_code(text: &str) -> Result<ParsedCode> {
    let text = text.trim();
    ensure!(text.len() <= 1024, "not a pairing code");
    let query = text
        .strip_prefix("ferrite-sync:1?")
        .context("not a Ferrite pairing code")?;
    let field = |name: &str| {
        query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v)
            .with_context(|| format!("the pairing code lacks {name:?}"))
    };
    Ok(ParsedCode {
        key: key32(field("k")?)?,
        secret: key32(field("s")?)?,
        addrs: field("a")?
            .split(',')
            .take(8)
            .filter_map(|a| a.parse().ok())
            .collect(),
        name: percent_decode_str(field("n")?)
            .decode_utf8_lossy()
            .into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unproven_connections_are_limited() {
        let ip = |n: u8| IpAddr::from([192, 168, 1, n]);
        let admits = |list: &[u8], from: u8| admit(list.iter().map(|&n| ip(n)), ip(from));
        assert!(admits(&[1, 1], 1));
        assert!(!admits(&[1, 1, 1], 1));
        assert!(admits(&[1, 1, 1], 2));
        assert!(admits(&[1, 2, 3, 4, 5, 6, 7], 8));
        assert!(!admits(&[1, 2, 3, 4, 5, 6, 7, 8], 9));
    }
}
