//! The computer for the emulator test (android/README.md): pairs with whoever
//! uses its code, offers one bookmark and sends that device one page.
//!
//! `sync_peer <directory> <code file> [seconds] [port]`. The code gives the address
//! 10.0.2.2, which from an Android emulator is this computer's loopback.

use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ferrite_sync::{
    Bookmarks, Changes, Collections, Engine, Host, Local, LocalParent, Options, SentPage, Service,
    Status, TreeBookmark, DEFAULT_PORT,
};

const BOOKMARK: &str = "http://sync.example.test/bookmark";
const PAGE: &str = "http://sync.example.test/sent";

struct Peer {
    paired: Mutex<Sender<String>>,
}

impl Host for Peer {
    fn instance(&self) -> Result<String> {
        Ok("sync-test-peer".into())
    }

    fn local(&self, _: Collections) -> Result<Local> {
        Ok(Local {
            bookmarks: Bookmarks::Tree(vec![TreeBookmark {
                key: 1,
                sync_id: Some("emulator-test-bookmark".into()),
                parent: LocalParent::Bar,
                folder: false,
                title: "From the test peer".into(),
                url: BOOKMARK.into(),
            }]),
            ..Local::default()
        })
    }

    fn apply(&self, changes: &Changes) -> Result<()> {
        println!("apply: {changes:?}");
        Ok(())
    }

    fn received(&self, pages: Vec<SentPage>) {
        println!("received: {pages:?}");
    }

    fn status(&self, status: Status) {
        println!("status: {status:?}");
        if let (Status::Paired(peer), Ok(paired)) = (status, self.paired.lock()) {
            let _ = paired.send(peer.id);
        }
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let dir = args.next().context("no directory")?;
    let code_file = args.next().context("no code file")?;
    let seconds = args.next().map_or(Ok(3600), |s| s.parse())?;
    let port = args.next().map_or(Ok(DEFAULT_PORT), |s| s.parse())?;
    let lifetime = Duration::from_secs(seconds);
    let end = Instant::now() + lifetime;

    let (paired, devices) = channel();
    let host = Arc::new(Peer {
        paired: Mutex::new(paired),
    });
    // Only this test uses bookmarks: tabs, history and settings stay the device's own.
    let engine = Engine::open(dir.as_ref(), "Test computer", "computer")?;
    engine.set_collections(Collections {
        bookmarks: true,
        history: false,
        tabs: false,
        settings: false,
    })?;
    let options = Options {
        port,
        // The emulator's connections arrive from 127.0.0.1.
        loopback: true,
        code_ttl: lifetime,
        ..Options::default()
    };
    let service = Service::start(Arc::new(engine), host, options)?;
    let code = service.start_pairing()?.text;
    let code = code.replace("127.0.0.1:", "10.0.2.2:");
    std::fs::write(&code_file, &code)?;
    println!("code written to {code_file}");

    while let Some(left) = end.checked_duration_since(Instant::now()) {
        if let Ok(device) = devices.recv_timeout(left) {
            service.send_page(&device, PAGE, "Sent from the test peer")?;
            println!("page sent");
        }
    }
    Ok(())
}
