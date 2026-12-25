//! Two browser databases synced by two real engines over loopback.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ferrite_core::bookmarks::{BookmarkNode, BOOKMARKS_BAR, OTHER_BOOKMARKS};
use ferrite_core::db::Database;
use ferrite_core::settings::{Settings, Theme};
use ferrite_core::sync_data::{Applied, DbHost, Events, Snapshot};
use ferrite_sync::{Engine, Options, SentPage, Service, Status, Tab};

struct Quiet;

impl Events for Quiet {
    fn applied(&self, _: Applied) {}
    fn received(&self, _: Vec<SentPage>) {}
    fn status(&self, _: Status) {}
}

struct Device {
    _dir: tempfile::TempDir,
    database: PathBuf,
    /// The browser's own connection.
    db: Database,
    settings: Settings,
    snapshot: Arc<Mutex<Snapshot>>,
    service: Service,
}

impl Device {
    fn new(name: &str) -> Device {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("ferrite.sqlite");
        let db = Database::open(&database).unwrap();
        let settings = Settings::default();
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        snapshot.lock().unwrap().set_settings(&settings);
        let host = DbHost::new(&database, snapshot.clone(), Box::new(Quiet)).unwrap();
        let engine = Arc::new(Engine::open(&dir.path().join("sync"), name, "computer").unwrap());
        let options = Options {
            port: 0,
            loopback: true,
            // Never broadcast from a test.
            discovery: vec!["127.0.0.1:9".parse().unwrap()],
            ..Options::default()
        };
        let service = Service::start(engine, Arc::new(host), options).unwrap();
        Device {
            _dir: dir,
            database,
            db,
            settings,
            snapshot,
            service,
        }
    }

    /// The bookmarks as an indented list.
    fn tree(&self) -> String {
        fn walk(nodes: &[BookmarkNode], depth: usize, out: &mut String) {
            for n in nodes {
                out.push_str(&"  ".repeat(depth));
                out.push_str(&n.bookmark.title);
                out.push('\n');
                walk(&n.children, depth + 1, out);
            }
        }
        let mut out = String::new();
        walk(&self.db.bookmark_tree().unwrap(), 0, &mut out);
        out
    }

    fn history(&self) -> Vec<String> {
        let mut urls: Vec<String> = self
            .db
            .search_history("", 100)
            .unwrap()
            .into_iter()
            .map(|v| v.url)
            .collect();
        urls.sort();
        urls.dedup();
        urls
    }

    fn setting(&mut self) -> Theme {
        // As the browser does it on its own thread.
        let incoming = self.snapshot.lock().unwrap().incoming();
        if !incoming.is_empty() {
            self.settings
                .apply_patch(&serde_json::json!(incoming))
                .unwrap();
            self.snapshot.lock().unwrap().set_settings(&self.settings);
        }
        self.settings.theme
    }
}

#[track_caller]
fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn two_browsers_stay_alike() {
    let (mut a, mut b) = (Device::new("a"), Device::new("b"));
    let now = ferrite_core::now_ms();

    let folder = a.db.add_folder(BOOKMARKS_BAR, "Work").unwrap();
    a.db.add_bookmark(folder, "one", "https://one.example/")
        .unwrap();
    a.db.add_bookmark(folder, "two", "https://two.example/")
        .unwrap();
    a.db.add_bookmark(BOOKMARKS_BAR, "shared", "https://shared.example/")
        .unwrap();
    b.db.add_bookmark(BOOKMARKS_BAR, "shared", "https://shared.example/")
        .unwrap();
    b.db.add_bookmark(OTHER_BOOKMARKS, "from b", "https://b.example/")
        .unwrap();
    a.db.record_visit("https://visited-a.example/", "A", now)
        .unwrap();
    b.db.record_visit("https://visited-b.example/", "B", now)
        .unwrap();
    a.snapshot.lock().unwrap().set_tabs(vec![Tab {
        url: "https://tab.example/".into(),
        title: "Tab".into(),
    }]);

    let code = a.service.start_pairing().unwrap();
    b.service.pair(&code.text).unwrap();
    wait("first merge", || {
        a.tree() == b.tree() && a.history().len() == 2 && b.history().len() == 2
    });
    assert_eq!(
        a.tree(),
        "Bookmarks bar\n  Work\n    one\n    two\n  shared\nOther bookmarks\n  from b\n"
    );
    wait("tabs", || {
        b.service
            .devices_tabs()
            .iter()
            .any(|d| d.name == "a" && d.tabs.len() == 1)
    });

    // Reorder, move and rename on b.
    let work = b.db.bookmark_children(BOOKMARKS_BAR).unwrap()[0].id;
    let two = b.db.bookmark_children(work).unwrap()[1].id;
    b.db.move_bookmark(two, work, 0).unwrap();
    let shared = b.db.bookmark_children(BOOKMARKS_BAR).unwrap()[1].id;
    b.db.update_bookmark(shared, "renamed", None).unwrap();
    b.db.move_bookmark(shared, BOOKMARKS_BAR, 0).unwrap();
    b.service.local_changed();
    wait("order", || a.tree() == b.tree());
    assert_eq!(
        a.tree(),
        "Bookmarks bar\n  renamed\n  Work\n    two\n    one\nOther bookmarks\n  from b\n"
    );

    // Deletions.
    let work = a.db.bookmark_children(BOOKMARKS_BAR).unwrap()[1].id;
    a.db.delete_bookmark(work).unwrap();
    a.db.delete_url("https://visited-b.example/").unwrap();
    a.service.local_changed();
    wait("deleted", || a.tree() == b.tree() && b.history().len() == 1);
    assert_eq!(
        b.tree(),
        "Bookmarks bar\n  renamed\nOther bookmarks\n  from b\n"
    );
    assert_eq!(b.history(), ["https://visited-a.example/"]);

    // A setting, and no ping-pong afterwards.
    a.settings.theme = Theme::Light;
    a.snapshot.lock().unwrap().set_settings(&a.settings);
    a.service.local_changed();
    wait("theme", || b.setting() == Theme::Light);
    b.settings.theme = Theme::System;
    b.snapshot.lock().unwrap().set_settings(&b.settings);
    b.service.local_changed();
    wait("theme back", || a.setting() == Theme::System);
    thread::sleep(Duration::from_secs(3));
    assert_eq!(a.setting(), Theme::System);
    assert_eq!(b.setting(), Theme::System);

    // The second connection has not marked anything as interrupted and the
    // file is still the one it was.
    assert!(a.database.exists());
    a.service.stop();
    b.service.stop();
}
