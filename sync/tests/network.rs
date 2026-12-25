//! Services talking over loopback, and a hostile client.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use blake2::digest::{KeyInit, Mac};
use ferrite_sync::*;

#[derive(Default)]
struct Data {
    bookmarks: Vec<FlatBookmark>,
    received: Vec<SentPage>,
    statuses: Vec<Status>,
}

#[derive(Default)]
struct Mem(Mutex<Data>);

impl Host for Mem {
    fn instance(&self) -> anyhow::Result<String> {
        Ok("db".into())
    }

    fn local(&self, _: Collections) -> anyhow::Result<Local> {
        Ok(Local {
            bookmarks: Bookmarks::Flat(self.0.lock().unwrap().bookmarks.clone()),
            ..Local::default()
        })
    }

    fn apply(&self, changes: &Changes) -> anyhow::Result<()> {
        let mut data = self.0.lock().unwrap();
        for op in &changes.bookmarks {
            match op {
                BookmarkOp::Put { url, title } => {
                    data.bookmarks.retain(|b| b.url != *url);
                    data.bookmarks.push(FlatBookmark {
                        url: url.clone(),
                        title: title.clone(),
                    });
                }
                BookmarkOp::Remove { url } => data.bookmarks.retain(|b| b.url != *url),
                _ => {}
            }
        }
        Ok(())
    }

    fn received(&self, pages: Vec<SentPage>) {
        self.0.lock().unwrap().received.extend(pages);
    }

    fn status(&self, status: Status) {
        self.0.lock().unwrap().statuses.push(status);
    }
}

struct Device {
    dir: tempfile::TempDir,
    host: Arc<Mem>,
    engine: Option<Arc<Engine>>,
    service: Option<Service>,
}

fn options() -> Options {
    Options {
        port: 0,
        loopback: true,
        // Never broadcast from a test.
        discovery: vec!["127.0.0.1:9".parse().unwrap()],
        ..Options::default()
    }
}

impl Device {
    fn new(opts: Options) -> Device {
        let mut d = Device {
            dir: tempfile::tempdir().unwrap(),
            host: Arc::default(),
            engine: None,
            service: None,
        };
        d.start(opts);
        d
    }

    fn start(&mut self, opts: Options) {
        let engine = Arc::new(Engine::open(self.dir.path(), "dev ice", "computer").unwrap());
        self.engine = Some(engine.clone());
        self.service = Some(Service::start(engine, self.host.clone(), opts).unwrap());
    }

    fn stop(&mut self) {
        let started = Instant::now();
        self.service.take().unwrap().stop();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
    }

    fn s(&self) -> &Service {
        self.service.as_ref().unwrap()
    }

    fn bookmark(&self, name: &str) {
        self.host.0.lock().unwrap().bookmarks.push(FlatBookmark {
            url: format!("https://{name}.example/"),
            title: name.into(),
        });
    }

    fn has(&self, name: &str) -> bool {
        let data = self.host.0.lock().unwrap();
        data.bookmarks.iter().any(|b| b.title == name)
    }

    fn pages(&self) -> Vec<String> {
        let data = self.host.0.lock().unwrap();
        data.received.iter().map(|p| p.url.clone()).collect()
    }

    fn count(&self, wanted: impl Fn(&Status) -> bool) -> usize {
        let data = self.host.0.lock().unwrap();
        data.statuses.iter().filter(|s| wanted(s)).count()
    }

    fn connected(&self) -> bool {
        self.s().peers().iter().any(|p| p.connected)
    }

    fn peer(&self) -> String {
        self.s().peers()[0].id.clone()
    }
}

#[track_caller]
fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn paired() -> (Device, Device) {
    let (a, b) = (Device::new(options()), Device::new(options()));
    let code = a.s().start_pairing().unwrap();
    b.s().pair(&code.text).unwrap();
    wait("both connected", || a.connected() && b.connected());
    (a, b)
}

fn field<'a>(code: &'a str, name: &str) -> &'a str {
    code.split(['?', '&'])
        .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
        .unwrap()
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .unwrap()
}

fn address(code: &str) -> SocketAddr {
    field(code, "a").parse().unwrap()
}

/// Everything the other side sends until it closes.
fn drain(mut stream: TcpStream) -> Vec<u8> {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut out = Vec::new();
    match stream.read_to_end(&mut out) {
        Ok(_) => {}
        Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{e}"),
    }
    out
}

fn send_frame(stream: &mut TcpStream, body: &[u8]) {
    stream
        .write_all(&(body.len() as u32).to_be_bytes())
        .unwrap();
    stream.write_all(body).unwrap();
}

fn read_frame(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut len = [0; 4];
    stream.read_exact(&mut len)?;
    let mut body = vec![0; u32::from_be_bytes(len) as usize];
    stream.read_exact(&mut body)?;
    Ok(body)
}

/// A client of our own, to say what a Ferrite would not.
fn raw_client(
    addr: SocketAddr,
    remote: &[u8],
    secret: Option<&[u8]>,
) -> (TcpStream, Option<snow::TransportState>) {
    let pattern = if secret.is_some() {
        "Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s"
    } else {
        "Noise_IK_25519_ChaChaPoly_BLAKE2s"
    };
    let key = snow::Builder::new(pattern.parse().unwrap())
        .generate_keypair()
        .unwrap();
    let psk: [u8; 32];
    let mut builder = snow::Builder::new(pattern.parse().unwrap())
        .local_private_key(&key.private)
        .unwrap()
        .remote_public_key(remote)
        .unwrap()
        .prologue(b"ferrite-sync/1")
        .unwrap();
    if let Some(s) = secret {
        psk = s.try_into().unwrap();
        builder = builder.psk(2, &psk).unwrap();
    }
    let mut hs = builder.build_initiator().unwrap();
    let mut buf = [0; 1024];
    let n = hs.write_message(&[], &mut buf).unwrap();
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    send_frame(&mut stream, &buf[..n]);
    let transport = read_frame(&mut stream).ok().and_then(|reply| {
        hs.read_message(&reply, &mut buf).ok()?;
        hs.into_transport_mode().ok()
    });
    (stream, transport)
}

#[test]
fn pair_sync_and_send_pages_both_ways() {
    let (a, b) = (Device::new(options()), Device::new(options()));
    a.bookmark("on-a");
    b.bookmark("on-b");
    let code = a.s().start_pairing().unwrap();
    assert!(code.text.starts_with("ferrite-sync:1?k="));
    assert!(code.text.ends_with("&n=dev%20ice"));
    let info = b.s().pair(&code.text).unwrap();
    assert_eq!(info.name, "dev ice");
    wait("bookmarks on both", || a.has("on-b") && b.has("on-a"));
    assert_eq!(a.count(|s| matches!(s, Status::Paired(_))), 1);

    // A change is gathered and sent by itself.
    a.bookmark("later");
    a.s().local_changed();
    wait("the change", || b.has("later"));

    a.s()
        .send_page(&a.peer(), "https://to-b.example/", "B")
        .unwrap();
    b.s()
        .send_page(&b.peer(), "https://to-a.example/", "A")
        .unwrap();
    wait("both pages", || {
        a.pages() == ["https://to-a.example/"] && b.pages() == ["https://to-b.example/"]
    });
    assert!(a.s().send_page(&a.peer(), "file:///x", "").is_err());
    let (mut a, mut b) = (a, b);
    a.stop();
    b.stop();
}

#[test]
fn reconnects_after_either_side_restarts() {
    let (mut a, mut b) = paired();
    a.stop();
    wait("b notices", || !b.connected());
    b.bookmark("while-away");
    b.s()
        .send_page(&b.peer(), "https://queued.example/", "Q")
        .unwrap();
    a.start(options()); // the stored port again
    b.s().sync_now();
    wait("queued data", || {
        a.has("while-away") && a.pages().len() == 1
    });
    b.stop();
    wait("a notices", || !a.connected());
    a.bookmark("more");
    b.start(options());
    wait("more", || b.has("more"));
}

#[test]
fn finds_a_moved_computer_by_udp() {
    let (mut a, mut b) = paired();
    let old = a.s().port().unwrap();
    b.stop();
    a.stop();
    // Someone else has the port now, so the computer takes another.
    let squatter = TcpListener::bind(("0.0.0.0", old)).unwrap();
    a.start(options());
    wait("listening", || a.s().port().is_some());
    let new = a.s().port().unwrap();
    assert_ne!(new, old);
    drop(squatter);
    a.bookmark("found");

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;

    // Only a device with the pair key gets an answer.
    let peers: serde_json::Value =
        serde_json::from_slice(&std::fs::read(b.dir.path().join("peers.json")).unwrap()).unwrap();
    let pair_key = unb64(peers["peers"][0]["pair_key"].as_str().unwrap());
    let ask = |key: &[u8], nonce: u8, sent: u64| {
        let nonce = [nonce; 16];
        let time = sent.to_be_bytes();
        let mut mac = <blake2::Blake2sMac256 as KeyInit>::new_from_slice(key).unwrap();
        mac.update(&nonce);
        mac.update(&time);
        let query = [&b"FSQ1"[..], &nonce, &time, &mac.finalize().into_bytes()].concat();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        udp.send_to(&query, ("127.0.0.1", new)).unwrap();
        let mut buf = [0; 128];
        udp.recv(&mut buf).ok().map(|n| buf[..n].to_vec())
    };
    assert!(ask(&[9; 32], 7, now).is_none());
    let answer = ask(&pair_key, 7, now).expect("an answer");
    assert!(ask(&pair_key, 7, now).is_none(), "a replay");
    assert!(ask(&pair_key, 8, now - 2 * 3600 * 1000).is_none(), "old");
    assert_eq!(&answer[..4], b"FSA1");
    assert_eq!(u16::from_be_bytes([answer[20], answer[21]]), new);

    b.start(Options {
        discovery: vec![SocketAddr::from(([127, 0, 0, 1], new))],
        ..options()
    });
    wait("discovered", || b.has("found"));
}

#[test]
fn a_code_works_once() {
    let (a, b, c) = (
        Device::new(options()),
        Device::new(options()),
        Device::new(options()),
    );
    let code = a.s().start_pairing().unwrap().text;
    b.s().pair(&code).unwrap();
    assert!(c.s().pair(&code).is_err());
    assert!(c.s().peers().is_empty(), "a failed pairing leaves nothing");
    assert_eq!(a.s().peers().len(), 1);
}

#[test]
fn wrong_secrets_do_not_void_the_code() {
    let (a, b) = (Device::new(options()), Device::new(options()));
    let code = a.s().start_pairing().unwrap().text;
    let wrong = code.replace(field(&code, "s"), &b64(&[5; 32]));
    for _ in 0..8 {
        assert!(b.s().pair(&wrong).is_err());
        thread::sleep(Duration::from_millis(30));
    }
    b.s().pair(&code).unwrap();
    assert_eq!(a.s().peers().len(), 1);
}

#[test]
fn an_expired_or_cancelled_code_fails() {
    let a = Device::new(Options {
        code_ttl: Duration::from_millis(300),
        ..options()
    });
    let b = Device::new(options());
    let code = a.s().start_pairing().unwrap().text;
    thread::sleep(Duration::from_millis(400));
    assert!(b.s().pair(&code).is_err());
    let code = a.s().start_pairing().unwrap().text;
    a.s().cancel_pairing();
    assert!(b.s().pair(&code).is_err());
    assert!(b.s().pair("ferrite-sync:1?k=abc").is_err());
    assert!(b.s().pair("https://example.com/").is_err());
}

#[test]
fn strangers_get_nothing() {
    let a = Device::new(Options {
        handshake: Duration::from_millis(500),
        ..options()
    });
    let code = a.s().start_pairing().unwrap().text;
    let addr = address(&code);
    let key = unb64(field(&code, "k"));

    let mut garbage = TcpStream::connect(addr).unwrap();
    send_frame(&mut garbage, &[0x42; 96]);
    assert!(drain(garbage).is_empty());

    let mut http = TcpStream::connect(addr).unwrap();
    http.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    assert!(drain(http).is_empty());

    let mut huge = TcpStream::connect(addr).unwrap();
    huge.write_all(&u32::MAX.to_be_bytes()).unwrap();
    assert!(drain(huge).is_empty());

    // A key that was never paired.
    let (stream, transport) = raw_client(addr, &key, None);
    assert!(transport.is_none());
    assert!(drain(stream).is_empty());

    // Slow bytes: the whole handshake has one deadline.
    let slow = TcpStream::connect(addr).unwrap();
    let mut writer = slow.try_clone().unwrap();
    let started = Instant::now();
    let trickle = thread::spawn(move || {
        for byte in [0u8, 0, 0, 96].into_iter().chain([1; 96]) {
            if writer.write_all(&[byte]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
    assert!(drain(slow).is_empty());
    assert!(started.elapsed() < Duration::from_secs(3));
    trickle.join().unwrap();

    // Only three at a time from one address without a proven key.
    let held: Vec<TcpStream> = (0..3).map(|_| TcpStream::connect(addr).unwrap()).collect();
    thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    assert!(drain(TcpStream::connect(addr).unwrap()).is_empty());
    assert!(started.elapsed() < Duration::from_millis(300));
    drop(held);
    assert!(a.s().peers().is_empty());
}

#[test]
fn an_oversize_message_ends_the_connection() {
    let a = Device::new(options());
    let code = a.s().start_pairing().unwrap().text;
    let (mut stream, transport) = raw_client(
        address(&code),
        &unb64(field(&code, "k")),
        Some(&unb64(field(&code, "s"))),
    );
    let mut noise = transport.unwrap();
    let mut buf = vec![0; 65535];
    let hello = br#"{"type":"hello","proto":1,"name":"raw","kind":"phone","epoch":"e","have":{"epoch":"","seq":0}}"#;
    let n = noise.write_message(hello, &mut buf).unwrap();
    send_frame(&mut stream, &buf[..n]);
    wait("paired", || a.s().peers().len() == 1);
    stream
        .write_all(&(16 * 1024 * 1024u32).to_be_bytes())
        .unwrap();
    drain(stream);
    wait("dropped", || !a.connected());
}

/// Forwards one connection after another, keeping what clients sent.
fn recorder(to: SocketAddr) -> (SocketAddr, Arc<Mutex<Vec<Vec<u8>>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let log: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let kept = log.clone();
    thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let Ok(server) = TcpStream::connect(to) else {
                continue;
            };
            let index = {
                let mut log = kept.lock().unwrap();
                log.push(Vec::new());
                log.len() - 1
            };
            let (mut from, mut into) = (client.try_clone().unwrap(), server.try_clone().unwrap());
            let kept = kept.clone();
            thread::spawn(move || {
                let mut buf = [0; 4096];
                while let Ok(n @ 1..) = from.read(&mut buf) {
                    kept.lock().unwrap()[index].extend_from_slice(&buf[..n]);
                    if into.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = into.shutdown(std::net::Shutdown::Both);
            });
            let (mut from, mut into) = (server, client);
            thread::spawn(move || {
                let _ = std::io::copy(&mut from, &mut into);
                let _ = into.shutdown(std::net::Shutdown::Both);
            });
        }
    });
    (addr, log)
}

#[test]
fn a_replayed_connection_gets_no_further_than_the_handshake() {
    let (a, mut b) = (Device::new(options()), Device::new(options()));
    let code = a.s().start_pairing().unwrap().text;
    let (proxy, log) = recorder(address(&code));
    b.s()
        .pair(&code.replace(field(&code, "a"), &proxy.to_string()))
        .unwrap();
    wait("connected", || a.connected());
    // A later, ordinary connection.
    b.stop();
    b.start(options());
    wait("again", || a.connected() && log.lock().unwrap().len() == 2);
    thread::sleep(Duration::from_millis(200));
    let recorded = log.lock().unwrap().clone();
    let before = a.count(|s| matches!(s, Status::Connected(_)));

    for (i, bytes) in recorded.iter().enumerate() {
        let mut replay = TcpStream::connect(address(&code)).unwrap();
        let _ = replay.write_all(bytes);
        // Neither the used code nor a handshake seen before is answered.
        assert!(drain(replay).is_empty(), "{i}");
    }
    assert_eq!(a.count(|s| matches!(s, Status::Connected(_))), before);
    assert!(a.connected(), "the real connection stays");
    assert_eq!(a.s().peers().len(), 1);
}

#[test]
fn forgetting_cuts_the_connection_at_once() {
    let (a, b) = paired();
    let id = a.peer();
    let started = Instant::now();
    a.s().forget(&id).unwrap();
    wait("cut", || !b.connected());
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(a.s().peers().is_empty());
    b.bookmark("after");
    b.s().sync_now();
    thread::sleep(Duration::from_millis(1500));
    assert!(!a.has("after") && !b.connected());
    // The one that connects can forget too, and pair anew.
    b.s().forget(&b.peer()).unwrap();
    let code = a.s().start_pairing().unwrap().text;
    b.s().pair(&code).unwrap();
    wait("paired again", || a.has("after"));
}

#[test]
fn a_phone_does_not_listen() {
    let a = Device::new(options());
    let phone = Device::new(Options {
        listen: false,
        ..options()
    });
    assert!(phone.s().start_pairing().is_err());
    let code = a.s().start_pairing().unwrap().text;
    a.bookmark("x");
    phone.s().pair(&code).unwrap();
    wait("synced", || phone.has("x"));
    assert!(phone.s().port().is_none());
    assert!(Path::new(&phone.dir.path().join("replica.json")).exists());
}

#[test]
fn clocks_far_apart_do_not_connect_and_the_computer_says_so() {
    let (a, mut b) = paired();
    b.stop();
    wait("a notices", || !a.connected());
    b.start(options());
    wait("again", || a.connected() && b.connected());
    b.stop();
    wait("a notices", || !a.connected());
    let engine = Arc::new(Engine::open(b.dir.path(), "dev ice", "computer").unwrap());
    engine.set_clock_offset(2 * 3600 * 1000);
    b.service = Some(Service::start(engine, b.host.clone(), options()).unwrap());
    wait("told", || {
        a.count(|s| matches!(s, Status::ClockSkew(_))) > 0
    });
    assert!(!a.connected() && !b.connected());
}

#[test]
fn switching_history_on_reconnects() {
    let (a, b) = paired();
    let connections = |d: &Device| d.count(|s| matches!(s, Status::Connected(_)));
    let off = Collections {
        history: false,
        ..Collections::default()
    };
    // The side that listens, then the side that connects.
    for device in [&a, &b] {
        let before = connections(device);
        device.s().set_collections(off).unwrap();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(connections(device), before, "off keeps the connection");
        device.s().set_collections(Collections::default()).unwrap();
        wait("connected anew", || {
            connections(device) > before && a.connected() && b.connected()
        });
    }
}
