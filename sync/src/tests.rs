//! Engines with in-memory databases, exchanging records without a network.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

use crate::engine::{Engine, Incoming, Peer};
use crate::record::{hlc, Record, DAY_MS, HISTORY_MAX};
use crate::testutil::Rng;
use crate::*;

#[derive(Clone, Default)]
struct Db {
    instance: u32,
    flat: bool,
    /// Tree rows; siblings in list order.
    tree: Vec<TreeBookmark>,
    flat_rows: Vec<FlatBookmark>,
    next_key: i64,
    history: BTreeMap<String, HistoryItem>,
    settings: BTreeMap<String, Value>,
    tabs: Vec<Tab>,
    received: Vec<SentPage>,
    fail_apply: bool,
}

impl Db {
    fn add(&mut self, parent: LocalParent, title: &str, url: &str, folder: bool) -> i64 {
        self.next_key += 1;
        self.tree.push(TreeBookmark {
            key: self.next_key,
            sync_id: None,
            parent,
            folder,
            title: title.into(),
            url: url.into(),
        });
        self.next_key
    }

    fn row(&self, id: &str) -> Option<usize> {
        self.tree
            .iter()
            .position(|r| r.sync_id.as_deref() == Some(id))
    }

    /// Like SQLite with ON DELETE CASCADE.
    fn delete(&mut self, key: i64) -> Vec<TreeBookmark> {
        let mut gone = vec![key];
        let mut i = 0;
        while i < gone.len() {
            let p = LocalParent::Key(gone[i]);
            gone.extend(self.tree.iter().filter(|r| r.parent == p).map(|r| r.key));
            i += 1;
        }
        let (removed, kept) = self.tree.drain(..).partition(|r| gone.contains(&r.key));
        self.tree = kept;
        removed
    }

    fn is_inside(&self, mut p: LocalParent, key: i64) -> bool {
        let mut steps = 0;
        while let LocalParent::Key(k) = p {
            if k == key || steps > self.tree.len() {
                return true;
            }
            p = self
                .tree
                .iter()
                .find(|r| r.key == k)
                .map_or(LocalParent::Other, |r| r.parent);
            steps += 1;
        }
        false
    }

    fn apply(&mut self, c: &Changes) {
        for op in &c.bookmarks {
            match op {
                BookmarkOp::Assign { key, id } => {
                    if let Some(r) = self.tree.iter_mut().find(|r| r.key == *key) {
                        r.sync_id = Some(id.clone());
                    }
                }
                BookmarkOp::Create {
                    id,
                    folder,
                    title,
                    url,
                } => {
                    let key = self.add(LocalParent::Other, title, url, *folder);
                    if let Some(r) = self.tree.iter_mut().find(|r| r.key == key) {
                        r.sync_id = Some(id.clone());
                    }
                }
                BookmarkOp::Update { id, title, url } => {
                    if let Some(i) = self.row(id) {
                        self.tree[i].title = title.clone();
                        self.tree[i].url = url.clone();
                    }
                }
                BookmarkOp::Arrange { parent, children } => {
                    let parent = match parent {
                        Folder::Bar => LocalParent::Bar,
                        Folder::Other => LocalParent::Other,
                        Folder::Id(id) => {
                            let i = self.row(id).expect("arranged folder exists");
                            LocalParent::Key(self.tree[i].key)
                        }
                    };
                    for id in children {
                        if let Some(i) = self.row(id) {
                            let mut r = self.tree.remove(i);
                            r.parent = parent;
                            self.tree.push(r);
                        }
                    }
                }
                BookmarkOp::Delete { id } => {
                    if let Some(i) = self.row(id) {
                        let removed = self.delete(self.tree[i].key);
                        assert_eq!(removed.len(), 1, "a delete took other rows along");
                    }
                }
                BookmarkOp::Put { url, title } => {
                    match self.flat_rows.iter_mut().find(|r| r.url == *url) {
                        Some(r) => r.title = title.clone(),
                        None => self.flat_rows.push(FlatBookmark {
                            url: url.clone(),
                            title: title.clone(),
                        }),
                    }
                }
                BookmarkOp::Remove { url } => self.flat_rows.retain(|r| r.url != *url),
            }
        }
        for op in &c.history {
            match op {
                HistoryOp::Put(h) => {
                    self.history.insert(h.url.clone(), h.clone());
                }
                HistoryOp::Remove { url } => {
                    self.history.remove(url);
                }
            }
        }
        for (k, v) in &c.settings {
            if self.settings.contains_key(k) {
                self.settings.insert(k.clone(), v.clone());
            }
        }
    }

    /// The tree as text lines, in order.
    fn outline(&self) -> Vec<String> {
        fn walk(db: &Db, p: LocalParent, path: &str, out: &mut Vec<String>) {
            for r in db.tree.iter().filter(|r| r.parent == p) {
                out.push(format!("{path}/{}|{}", r.title, r.url));
                if r.folder {
                    walk(
                        db,
                        LocalParent::Key(r.key),
                        &format!("{path}/{}", r.title),
                        out,
                    );
                }
            }
        }
        let mut out = Vec::new();
        walk(self, LocalParent::Bar, "bar", &mut out);
        walk(self, LocalParent::Other, "other", &mut out);
        out
    }

    fn urls(&self) -> BTreeSet<String> {
        if self.flat {
            self.flat_rows.iter().map(|r| r.url.clone()).collect()
        } else {
            self.tree
                .iter()
                .filter(|r| !r.folder)
                .map(|r| r.url.clone())
                .collect()
        }
    }
}

#[derive(Default)]
struct Mem(Mutex<Db>);

impl Host for Mem {
    fn instance(&self) -> Result<String> {
        Ok(self.0.lock().unwrap().instance.to_string())
    }

    fn local(&self, _: Collections) -> Result<Local> {
        let db = self.0.lock().unwrap();
        let mut history: Vec<HistoryItem> = db.history.values().cloned().collect();
        history.sort_by_key(|h| -h.last);
        history.truncate(HISTORY_MAX);
        Ok(Local {
            bookmarks: if db.flat {
                Bookmarks::Flat(db.flat_rows.clone())
            } else {
                Bookmarks::Tree(db.tree.clone())
            },
            history,
            settings: db.settings.clone(),
            tabs: db.tabs.clone(),
        })
    }

    fn apply(&self, changes: &Changes) -> Result<()> {
        let mut db = self.0.lock().unwrap();
        if db.fail_apply {
            bail!("disk full");
        }
        db.apply(changes);
        Ok(())
    }

    fn received(&self, pages: Vec<SentPage>) {
        self.0.lock().unwrap().received.extend(pages);
    }

    fn status(&self, _: Status) {}
}

struct Node {
    dir: tempfile::TempDir,
    engine: Engine,
    host: Arc<Mem>,
}

impl Node {
    fn new(name: &str) -> Node {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(dir.path(), name, "computer").unwrap();
        Node {
            dir,
            engine,
            host: Arc::default(),
        }
    }

    fn flat(name: &str) -> Node {
        let n = Node::new(name);
        n.db(|d| d.flat = true);
        n
    }

    fn reopen(&mut self) {
        self.engine = Engine::open(self.dir.path(), "again", "computer").unwrap();
    }

    fn db<R>(&self, f: impl FnOnce(&mut Db) -> R) -> R {
        f(&mut self.host.0.lock().unwrap())
    }

    fn id(&self) -> String {
        self.engine.identity().unwrap().id().into()
    }

    fn bookmark(&self, title: &str) -> String {
        let url = format!("https://{title}.example/");
        self.db(|d| {
            if d.flat {
                d.flat_rows.push(FlatBookmark {
                    url: url.clone(),
                    title: title.into(),
                });
            } else {
                d.add(LocalParent::Bar, title, &url, false);
            }
        });
        url
    }

    fn folder(&self, title: &str, parent: LocalParent) -> i64 {
        self.db(|d| d.add(parent, title, "", true))
    }

    fn key(&self, title: &str) -> i64 {
        self.db(|d| d.tree.iter().find(|r| r.title == title).unwrap().key)
    }

    fn scan(&self) {
        self.engine.step(&*self.host, None).unwrap();
    }

    fn seq(&self) -> u64 {
        self.engine.replica().seq
    }
}

fn pair(a: &Node, b: &Node) {
    a.engine.expect_pairing();
    for (x, y) in [(a, b), (b, a)] {
        x.engine
            .add_peer(Peer {
                id: y.id(),
                name: "peer".into(),
                kind: "computer".into(),
                pair_key: String::new(),
                addrs: Vec::new(),
                connect: false,
            })
            .unwrap();
    }
}

struct Way<'a> {
    from: &'a Node,
    to: &'a Node,
    /// Epochs of the two, and what `from` has sent.
    from_epoch: String,
    to_epoch: String,
    cursor: u64,
    first: bool,
}

/// What a connection does, until neither side has anything more.
fn sync(a: &Node, b: &Node) {
    a.scan();
    b.scan();
    let (ea, have_a) = a.engine.have(&b.id());
    let (eb, have_b) = b.engine.have(&a.id());
    let ca = a
        .engine
        .peer_hello(&b.id(), &ea, &eb, (&have_b.epoch, have_b.seq))
        .unwrap();
    let cb = b
        .engine
        .peer_hello(&a.id(), &eb, &ea, (&have_a.epoch, have_a.seq))
        .unwrap();
    let mut ways = [
        Way {
            from: a,
            to: b,
            from_epoch: ea.clone(),
            to_epoch: eb.clone(),
            cursor: ca,
            first: true,
        },
        Way {
            from: b,
            to: a,
            from_epoch: eb,
            to_epoch: ea,
            cursor: cb,
            first: true,
        },
    ];
    for round in 0.. {
        assert!(round < 50, "the two never settle");
        let mut sent = false;
        for w in &mut ways {
            let (records, upto, more) = w
                .from
                .engine
                .batch(&w.to.id(), &w.from_epoch, &w.to_epoch, w.cursor)
                .unwrap();
            w.cursor = upto;
            if records.is_empty() && !w.first {
                continue;
            }
            w.first = false;
            sent = true;
            // Through JSON, as on the wire.
            let records = serde_json::from_slice(&serde_json::to_vec(&records).unwrap()).unwrap();
            let step =
                w.to.engine
                    .step(
                        &*w.to.host,
                        Some(Incoming {
                            peer: &w.from.id(),
                            epoch: &w.to_epoch,
                            peer_epoch: &w.from_epoch,
                            records,
                            upto,
                            more,
                            generation: w.to.engine.generation(),
                        }),
                    )
                    .unwrap();
            if step.first_merge {
                w.to.scan();
            }
        }
        if !sent {
            return;
        }
    }
}

fn joined() -> (Node, Node) {
    let (a, b) = (Node::new("a"), Node::new("b"));
    pair(&a, &b);
    (a, b)
}

/// Feed records to `to` as if a paired peer had sent them.
fn inject(to: &Node, from: &Node, records: Vec<Record>) {
    let (epoch, have) = to.engine.have(&from.id());
    to.engine
        .step(
            &*to.host,
            Some(Incoming {
                peer: &from.id(),
                epoch: &epoch,
                peer_epoch: &have.epoch,
                records,
                upto: have.seq,
                more: false,
                generation: to.engine.generation(),
            }),
        )
        .unwrap();
}

fn record(c: &str, id: &str, v: Value, node: &Node) -> Record {
    Record {
        c: c.into(),
        id: id.into(),
        v,
        t: hlc(node.engine.now()),
        d: "stranger".into(),
        extra: Map::new(),
    }
}

#[test]
fn first_sync_merges_and_never_deletes() {
    let (a, b) = (Node::new("a"), Node::new("b"));
    a.bookmark("common");
    a.bookmark("only-a");
    b.bookmark("only-b");
    b.bookmark("common");
    pair(&a, &b);
    sync(&a, &b);
    let outline = a.db(|d| d.outline());
    assert_eq!(outline, b.db(|d| d.outline()));
    assert_eq!(outline.len(), 3, "{outline:?}");
    assert!(a.dir.path().join("bookmarks-before-sync.json").exists());
    let (sa, sb) = (a.seq(), b.seq());
    sync(&a, &b);
    assert_eq!((a.seq(), b.seq()), (sa, sb), "nothing changes by itself");
}

#[test]
fn a_newcomer_loses_no_item_to_an_old_deletion_and_takes_the_settings() {
    let (a, b) = joined();
    a.bookmark("x");
    a.db(|d| d.settings.insert("theme".into(), json!("light")));
    sync(&a, &b);
    a.db(|d| d.tree.clear());
    sync(&a, &b);
    assert!(b.db(|d| d.tree.is_empty()));

    let c = Node::new("c");
    c.bookmark("x");
    c.db(|d| d.settings.insert("theme".into(), json!("dark")));
    pair(&a, &c);
    sync(&a, &c);
    assert_eq!(c.db(|d| d.urls().len()), 1, "c keeps its bookmark");
    assert_eq!(a.db(|d| d.urls().len()), 1, "and a gets it back");
    assert_eq!(c.db(|d| d.settings["theme"].clone()), "light");
}

#[test]
fn another_database_deletes_nothing() {
    for flat in [false, true] {
        let (a, b) = if flat {
            (Node::new("a"), Node::flat("b"))
        } else {
            joined()
        };
        if flat {
            pair(&a, &b);
        }
        a.bookmark("x");
        b.bookmark("y");
        sync(&a, &b);
        let before = a.db(|d| d.outline());
        let epoch = b.engine.replica().epoch;
        b.db(|d| {
            d.instance += 1;
            d.tree.clear();
            d.flat_rows.clear();
        });
        sync(&a, &b);
        assert_ne!(b.engine.replica().epoch, epoch);
        assert_eq!(a.db(|d| d.outline()), before);
        assert_eq!(b.db(|d| d.urls()), a.db(|d| d.urls()));
    }
}

#[test]
fn a_corrupt_replica_is_set_aside_and_deletes_nothing() {
    let (a, mut b) = joined();
    a.bookmark("x");
    sync(&a, &b);
    let epoch = b.engine.replica().epoch;
    std::fs::write(b.dir.path().join("replica.json"), b"{ half a fi").unwrap();
    b.db(|d| d.tree.clear()); // even with an emptied database
    b.reopen();
    assert!(b.dir.path().join("replica.json.corrupt").exists());
    assert_ne!(b.engine.replica().epoch, epoch);
    sync(&a, &b);
    assert_eq!(a.db(|d| d.urls().len()), 1);
    assert_eq!(b.db(|d| d.urls().len()), 1);
}

#[cfg(unix)]
#[test]
fn files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let (a, b) = joined();
    sync(&a, &b);
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(a.dir.path()), 0o700);
    for f in ["identity.json", "peers.json", "replica.json"] {
        assert_eq!(mode(&a.dir.path().join(f)), 0o600, "{f}");
    }
}

#[test]
fn dying_between_apply_and_save_loses_nothing() {
    let (a, mut b) = joined();
    a.bookmark("one");
    a.bookmark("two");
    sync(&a, &b);
    let saved = std::fs::read(b.dir.path().join("replica.json")).unwrap();
    a.bookmark("three");
    a.db(|d| {
        let k = d.tree[0].key;
        d.delete(k);
    });
    sync(&a, &b);
    let want = a.db(|d| d.outline());
    assert_eq!(b.db(|d| d.outline()), want);
    // The database has the changes, the replica does not.
    std::fs::write(b.dir.path().join("replica.json"), saved).unwrap();
    b.reopen();
    sync(&a, &b);
    assert_eq!(a.db(|d| d.outline()), want);
    assert_eq!(b.db(|d| d.outline()), want);
}

#[test]
fn a_failed_apply_changes_nothing_and_is_retried() {
    let (a, b) = joined();
    sync(&a, &b);
    a.bookmark("x");
    b.db(|d| d.fail_apply = true);
    a.scan();
    let (records, upto, more) = {
        let (ea, _) = a.engine.have(&b.id());
        let (eb, _) = b.engine.have(&a.id());
        a.engine.batch(&b.id(), &ea, &eb, 0).unwrap()
    };
    let (eb, have) = b.engine.have(&a.id());
    let before = b.engine.replica();
    let failed = b.engine.step(
        &*b.host,
        Some(Incoming {
            peer: &a.id(),
            epoch: &eb,
            peer_epoch: &have.epoch,
            records,
            upto,
            more,
            generation: b.engine.generation(),
        }),
    );
    assert!(failed.is_err());
    assert_eq!(b.engine.replica().entries, before.entries);
    assert_eq!(b.engine.replica().peers, before.peers);
    b.db(|d| d.fail_apply = false);
    sync(&a, &b);
    assert_eq!(b.db(|d| d.urls().len()), 1);
}

#[test]
fn folders_stay_a_tree() {
    let (a, b) = joined();
    a.folder("F", LocalParent::Bar);
    a.folder("G", LocalParent::Bar);
    sync(&a, &b);
    // Each moves one folder into the other: a loop when merged.
    for (node, child, parent) in [(&a, "F", "G"), (&b, "G", "F")] {
        let (c, p) = (node.key(child), node.key(parent));
        node.db(|d| d.tree.iter_mut().find(|r| r.key == c).unwrap().parent = LocalParent::Key(p));
    }
    sync(&a, &b);
    sync(&a, &b);
    let outline = a.db(|d| d.outline());
    assert_eq!(outline, b.db(|d| d.outline()));
    assert_eq!(outline, ["other/F|", "other/G|"]);

    // One deletes a folder that the other adds to.
    let f = a.key("F");
    a.db(|d| d.delete(f));
    let f = b.key("F");
    b.db(|d| d.add(LocalParent::Key(f), "kept", "https://kept.example/", false));
    sync(&a, &b);
    sync(&a, &b);
    let outline = a.db(|d| d.outline());
    assert_eq!(outline, b.db(|d| d.outline()));
    assert!(
        outline.contains(&"other/kept|https://kept.example/".to_string()),
        "{outline:?}"
    );
    assert_eq!(outline.len(), 2);
}

#[test]
fn local_only_bookmarks_survive_a_folder_deleted_elsewhere() {
    let (a, b) = joined();
    a.folder("F", LocalParent::Bar);
    sync(&a, &b);
    let f = b.key("F");
    b.db(|d| d.add(LocalParent::Key(f), "script", "javascript:void(0)", false));
    sync(&a, &b);
    assert_eq!(a.db(|d| d.tree.len()), 1, "not sent");
    let f = a.key("F");
    a.db(|d| d.delete(f));
    sync(&a, &b);
    assert_eq!(b.db(|d| d.outline()), ["other/script|javascript:void(0)"]);
}

#[test]
fn moving_one_bookmark_changes_one_record() {
    let (a, b) = joined();
    for t in ["a", "b", "c", "d", "e"] {
        a.bookmark(t);
    }
    sync(&a, &b);
    let seq = a.seq();
    a.db(|d| {
        let last = d.tree.pop().unwrap();
        d.tree.insert(1, last);
    });
    a.scan();
    let entries = a.engine.replica().entries;
    assert_eq!(entries.values().filter(|e| e.seq > seq).count(), 1);
    sync(&a, &b);
    assert_eq!(a.db(|d| d.outline()), b.db(|d| d.outline()));
}

#[test]
fn flat_and_tree_databases() {
    let a = Node::new("computer");
    let b = Node::flat("phone");
    let f = a.folder("Work", LocalParent::Bar);
    a.db(|d| {
        d.add(LocalParent::Key(f), "Shared", "https://s.example/", false);
        d.add(LocalParent::Bar, "Twice", "https://s.example/", false);
    });
    b.db(|d| {
        d.flat_rows.push(FlatBookmark {
            url: "https://s.example/".into(),
            title: "Phone's name".into(),
        })
    });
    b.bookmark("phone-only");
    pair(&a, &b);
    sync(&a, &b);
    // No duplicate of what the computer already had in a folder.
    assert_eq!(a.db(|d| d.tree.len()), 4, "{:?}", a.db(|d| d.outline()));
    assert!(a
        .db(|d| d.outline())
        .contains(&"other/phone-only|https://phone-only.example/".to_string()));
    assert_eq!(b.db(|d| d.urls()), a.db(|d| d.urls()));

    // A title changed on the phone reaches both places, keeping folders.
    b.db(|d| {
        d.flat_rows
            .iter_mut()
            .find(|r| r.url == "https://s.example/")
            .unwrap()
            .title = "Renamed".into()
    });
    sync(&a, &b);
    let outline = a.db(|d| d.outline());
    assert!(outline.contains(&"bar/Work/Renamed|https://s.example/".to_string()));
    assert!(outline.contains(&"bar/Renamed|https://s.example/".to_string()));

    // A changed address on the computer replaces the phone's row.
    a.db(|d| {
        for r in d.tree.iter_mut().filter(|r| r.title == "phone-only") {
            r.url = "https://moved.example/".into();
        }
    });
    sync(&a, &b);
    assert_eq!(b.db(|d| d.urls()), a.db(|d| d.urls()));

    // Deleting on the phone removes every copy, and leaves folders alone.
    b.db(|d| d.flat_rows.retain(|r| r.url != "https://s.example/"));
    sync(&a, &b);
    assert_eq!(
        a.db(|d| d.outline()),
        ["bar/Work|", "other/phone-only|https://moved.example/"]
    );
}

#[test]
fn switching_a_collection_off_and_on_deletes_nothing() {
    let (a, b) = joined();
    a.bookmark("x");
    sync(&a, &b);
    let off = Collections {
        bookmarks: false,
        ..Collections::default()
    };
    b.engine.set_collections(off).unwrap();
    b.db(|d| d.tree.clear());
    sync(&a, &b);
    b.engine.set_collections(Collections::default()).unwrap();
    sync(&a, &b);
    assert_eq!(a.db(|d| d.urls().len()), 1);
    assert_eq!(b.db(|d| d.urls().len()), 1);
}

#[test]
fn a_long_absent_peer_brings_nothing_back() {
    let (a, b) = joined();
    let gone = a.bookmark("gone");
    a.bookmark("stays");
    sync(&a, &b);
    a.db(|d| {
        d.tree.retain(|r| r.url != gone);
    });
    a.scan();
    // 200 days pass for both; the tombstone is forgotten.
    for n in [&a, &b] {
        n.engine.set_clock_offset(200 * DAY_MS as i64);
    }
    a.scan();
    assert!(a.engine.replica().entries.values().all(|e| !e.r.deleted()));
    b.bookmark("new-on-b");
    sync(&a, &b);
    let urls = a.db(|d| d.urls());
    assert!(!urls.contains(&gone), "{urls:?}");
    assert!(urls.contains("https://new-on-b.example/"));
    assert!(urls.contains("https://stays.example/"));
    // The absent one keeps what it has: nothing is deleted on a guess.
    assert_eq!(b.db(|d| d.urls().len()), 3);
}

#[test]
fn unknown_collections_and_keys_are_kept_and_passed_on() {
    let (a, b) = joined();
    let c = Node::new("c");
    pair(&b, &c);
    sync(&a, &b);
    let mut strange = record("notes", "n1", json!({"text": "hi"}), &a);
    strange.extra.insert("flag".into(), json!(true));
    let url = "https://k.example/";
    let mut bm = record(
        "bookmarks",
        "k1",
        json!({"kind":"url","parent":"bar","pos":"V","url":url,"title":"k","icon":"star"}),
        &a,
    );
    bm.extra.insert("new".into(), json!(1));
    inject(&b, &a, vec![strange, bm]);
    // A rename keeps the value's and the record's unknown keys.
    b.db(|d| d.tree[0].title = "renamed".into());
    sync(&b, &c);
    let r = c.engine.replica();
    assert_eq!(r.get("notes", "n1").unwrap().r.extra["flag"], true);
    let k = &r.get("bookmarks", "k1").unwrap().r;
    assert_eq!(k.str("title"), "renamed");
    assert_eq!(k.str("icon"), "star");
    assert_eq!(k.extra["new"], 1);
}

#[test]
fn what_a_peer_sends_is_checked() {
    let (a, b) = joined();
    sync(&a, &b);
    let bm = |id: &str, url: &str| {
        record(
            "bookmarks",
            id,
            json!({"kind":"url","parent":"bar","pos":"V","url":url,"title":"t"}),
            &a,
        )
    };
    let mut ahead = bm("late", "https://late.example/");
    ahead.t = hlc(a.engine.now() + 2 * DAY_MS);
    let mut tabs = record("tabs", "someone", json!({"name":"x","tabs":[]}), &a);
    tabs.d = "another".into();
    let mut homepage = record("settings", "homepage", json!("file:///etc/passwd"), &a);
    homepage.d = "x".into();
    b.db(|d| d.settings.insert("homepage".into(), json!("")));
    inject(
        &b,
        &a,
        vec![
            bm("j", "javascript:alert(1)"),
            bm("f", "file:///etc/passwd"),
            bm("i", "ferrite://settings/"),
            bm("h", &format!("https://x.example/{}", "a".repeat(5000))),
            record(
                "history",
                "h",
                json!({"url":"data:,1","title":"","last":1,"count":1}),
                &a,
            ),
            record(
                "sent",
                "s",
                json!({"to":b.id(),"from":a.id(),"url":"javascript:1","title":"","at":1}),
                &a,
            ),
            ahead,
            tabs,
            homepage,
        ],
    );
    assert!(b.db(|d| d.tree.is_empty() && d.history.is_empty() && d.received.is_empty()));
    assert_eq!(b.db(|d| d.settings["homepage"].clone()), "");
    assert!(b.engine.devices_tabs().iter().all(|d| d.id == a.id()));
}

#[test]
fn values_that_are_not_synced_stay() {
    let (a, b) = joined();
    for n in [&a, &b] {
        n.db(|d| d.settings.insert("homepage".into(), json!("")));
    }
    sync(&a, &b);
    b.db(|d| d.settings.insert("homepage".into(), json!("example.com")));
    a.db(|d| {
        d.settings
            .insert("homepage".into(), json!("https://h.example/"))
    });
    sync(&a, &b);
    assert_eq!(b.db(|d| d.settings["homepage"].clone()), "example.com");
}

#[test]
fn history_limits_are_not_deletions() {
    let (a, b) = joined();
    let now = a.engine.now() as i64;
    let visit = |url: &str, last: i64| HistoryItem {
        url: url.into(),
        title: url.into(),
        last,
        count: 1,
    };
    let old = now - 89 * DAY_MS as i64;
    a.db(|d| {
        d.history.insert(
            "https://old.example/".into(),
            visit("https://old.example/", old),
        )
    });
    b.db(|d| {
        d.history.insert(
            "https://cleared.example/".into(),
            visit("https://cleared.example/", now),
        )
    });
    sync(&a, &b);
    assert_eq!(a.db(|d| d.history.len()), 2);
    assert_eq!(b.db(|d| d.history.len()), 2);

    // Removing an entry is a deletion.
    b.db(|d| d.history.remove("https://cleared.example/"));
    sync(&a, &b);
    assert_eq!(a.db(|d| d.history.len()), 1);

    // Growing too old is not.
    b.engine.set_clock_offset(2 * DAY_MS as i64);
    b.db(|d| d.history.clear());
    b.scan();
    assert!(b
        .engine
        .replica()
        .collection("history")
        .all(|(_, e)| e.r.u64("last") as i64 != old));
    sync(&a, &b);
    assert_eq!(a.db(|d| d.history.len()), 1);
}

#[test]
fn a_full_history_drops_its_oldest_without_deleting() {
    let (a, b) = joined();
    let now = a.engine.now() as i64;
    let fill = |n: &Node, from: usize, to: usize| {
        n.db(|d| {
            for i in from..to {
                let url = format!("https://h.example/{i}");
                d.history.insert(
                    url.clone(),
                    HistoryItem {
                        url,
                        title: "t".into(),
                        last: now - 100_000 + i as i64,
                        count: 1,
                    },
                );
            }
        })
    };
    fill(&a, 0, HISTORY_MAX);
    sync(&a, &b);
    assert_eq!(b.db(|d| d.history.len()), HISTORY_MAX);
    // Newer visits push the oldest off the end of the list the host gives.
    fill(&a, HISTORY_MAX, HISTORY_MAX + 10);
    sync(&a, &b);
    assert!(a
        .engine
        .replica()
        .collection("history")
        .all(|(_, e)| !e.r.deleted()));
    assert_eq!(b.db(|d| d.history.len()), HISTORY_MAX + 10);
}

#[test]
fn ids_are_derived_the_same_way() {
    let id_of = |n: &Node| {
        n.db(|d| {
            d.tree
                .iter()
                .map(|r| r.sync_id.clone().unwrap())
                .collect::<Vec<_>>()
        })
    };
    let make = || {
        let (a, b) = joined();
        let f = a.folder("F", LocalParent::Bar);
        a.db(|d| {
            d.add(LocalParent::Key(f), "one", "https://x.example/", false);
            d.add(LocalParent::Key(f), "two", "https://x.example/", false);
            d.add(LocalParent::Other, "one", "https://x.example/", false);
        });
        a.scan();
        drop(b);
        id_of(&a)
    };
    let (first, second) = (make(), make());
    assert_eq!(first, second);
    assert_eq!(first.iter().collect::<BTreeSet<_>>().len(), 4);
}

#[test]
fn pages_are_shown_once_and_tabs_travel() {
    let (a, b) = joined();
    let c = Node::new("c");
    pair(&b, &c);
    a.db(|d| {
        d.tabs = vec![
            Tab {
                url: "https://t.example/".into(),
                title: "T".into(),
            },
            Tab {
                url: "ferrite://settings/".into(),
                title: "S".into(),
            },
        ]
    });
    sync(&a, &b);
    sync(&b, &c);
    let seen = c.engine.devices_tabs();
    let from_a = seen.iter().find(|d| d.id == a.id()).unwrap();
    assert_eq!(from_a.tabs.len(), 1);

    // Sent to a device only reached through another.
    assert!(a.engine.send_page(&c.id(), "javascript:1", "").is_err());
    assert!(a
        .engine
        .send_page("nobody", "https://p.example/", "")
        .is_err());
    a.engine
        .send_page(&b.id(), "https://p.example/", "P")
        .unwrap();
    for _ in 0..2 {
        sync(&a, &b);
    }
    assert_eq!(b.db(|d| d.received.len()), 1);
    assert_eq!(b.db(|d| d.received[0].from.clone()), a.id());
    assert!(a.engine.replica().pages_for(&b.id()).is_empty());
}

/// One random edit, as a user would make it. Returns removed addresses.
fn edit(n: &Node, rng: &mut Rng, serial: &mut u32, added: &mut BTreeSet<String>) -> Vec<String> {
    *serial += 1;
    let name = format!("n{serial}");
    let url = format!("https://{name}.example/");
    let now = n.engine.now() as i64;
    n.db(|d| {
        let action = rng.below(9);
        if action == 6 {
            let u = format!("https://h{}.example/", rng.below(8));
            let item = HistoryItem {
                url: u.clone(),
                title: name.clone(),
                last: now + i64::from(*serial),
                count: rng.below(9) as i64,
            };
            if rng.below(4) == 0 {
                d.history.remove(&u);
            } else {
                d.history.insert(u, item);
            }
            return Vec::new();
        }
        if action == 7 {
            d.settings.insert(
                "theme".into(),
                json!(["dark", "light", "system"][rng.below(3)]),
            );
            return Vec::new();
        }
        if d.flat {
            let len = d.flat_rows.len();
            match action {
                0..=3 => {
                    added.insert(url.clone());
                    d.flat_rows.push(FlatBookmark { url, title: name });
                }
                4 if len > 0 => d.flat_rows[rng.below(len)].title = name,
                5 if len > 0 => return vec![d.flat_rows.remove(rng.below(len)).url],
                _ => {}
            }
            return Vec::new();
        }
        let folders: Vec<i64> = d.tree.iter().filter(|r| r.folder).map(|r| r.key).collect();
        let somewhere = |rng: &mut Rng| match rng.below(folders.len() + 2) {
            0 => LocalParent::Bar,
            1 => LocalParent::Other,
            i => LocalParent::Key(folders[i - 2]),
        };
        let len = d.tree.len();
        match action {
            0..=2 => {
                added.insert(url.clone());
                let parent = somewhere(rng);
                d.add(parent, &name, &url, false);
            }
            3 => {
                let parent = somewhere(rng);
                d.add(parent, &name, "", true);
            }
            4 if len > 0 => d.tree[rng.below(len)].title = name,
            5 if len > 0 && rng.below(2) == 0 => {
                let key = d.tree[rng.below(len)].key;
                return d
                    .delete(key)
                    .into_iter()
                    .filter(|r| !r.folder)
                    .map(|r| r.url)
                    .collect();
            }
            8 if len > 0 => {
                let mut row = d.tree.remove(rng.below(len));
                let parent = somewhere(rng);
                if !row.folder || !d.is_inside(parent, row.key) {
                    row.parent = parent;
                }
                let at = rng.below(d.tree.len() + 1);
                d.tree.insert(at, row);
            }
            _ => {}
        }
        Vec::new()
    })
}

fn converge(seed: u64, mishaps: bool) {
    let mut rng = Rng::new(seed);
    let mut nodes = [Node::new("a"), Node::new("b"), Node::flat("c")];
    for n in &nodes {
        n.db(|d| d.settings.insert("theme".into(), json!("dark")));
    }
    pair(&nodes[0], &nodes[1]);
    pair(&nodes[0], &nodes[2]);
    pair(&nodes[1], &nodes[2]);
    let (mut serial, mut added, mut removed) = (0, BTreeSet::new(), BTreeSet::new());
    let pairs = [(0, 1), (0, 2), (1, 2)];
    for _ in 0..120 {
        let k = if mishaps { rng.below(30) } else { 0 };
        if k == 29 {
            let n = rng.below(3);
            match rng.below(4) {
                0 => {
                    removed.extend(nodes[n].db(|d| d.urls()));
                    nodes[n].db(|d| {
                        d.instance += 1;
                        d.tree.clear();
                        d.flat_rows.clear();
                        d.history.clear();
                    });
                }
                1 => {
                    std::fs::write(nodes[n].dir.path().join("replica.json"), b"x").unwrap();
                    nodes[n].reopen();
                }
                2 => {
                    let off = Collections {
                        bookmarks: false,
                        history: rng.below(2) == 0,
                        ..Collections::default()
                    };
                    nodes[n].engine.set_collections(off).unwrap();
                }
                _ => {
                    nodes[n]
                        .engine
                        .set_collections(Collections::default())
                        .unwrap();
                }
            }
        } else if k == 28 {
            // Dies between apply and save.
            let (x, y) = pairs[rng.below(3)];
            let saved = std::fs::read(nodes[x].dir.path().join("replica.json")).ok();
            sync(&nodes[x], &nodes[y]);
            if let Some(saved) = saved {
                std::fs::write(nodes[x].dir.path().join("replica.json"), saved).unwrap();
                nodes[x].reopen();
            }
        } else if rng.below(5) == 0 {
            let (x, y) = pairs[rng.below(3)];
            sync(&nodes[x], &nodes[y]);
        } else {
            let n = &nodes[rng.below(3)];
            removed.extend(edit(n, &mut rng, &mut serial, &mut added));
        }
    }
    for n in &nodes {
        n.engine.set_collections(Collections::default()).unwrap();
    }
    for _ in 0..4 {
        for (x, y) in pairs {
            sync(&nodes[x], &nodes[y]);
        }
    }
    let [a, b, c] = &nodes;
    let outline = a.db(|d| d.outline());
    assert_eq!(outline, b.db(|d| d.outline()), "seed {seed}");
    assert_eq!(a.db(|d| d.urls()), c.db(|d| d.urls()), "seed {seed}");
    let titles: HashMap<String, String> = c.db(|d| {
        d.flat_rows
            .iter()
            .map(|r| (r.url.clone(), r.title.clone()))
            .collect()
    });
    for (url, title) in titles {
        let line = format!("/{title}|{url}");
        assert!(
            outline.iter().any(|l| l.ends_with(&line)),
            "seed {seed}: {line}"
        );
    }
    let kept = a.db(|d| d.urls());
    for url in added.difference(&removed) {
        assert!(kept.contains(url), "seed {seed}: lost {url}");
    }
    for n in [b, c] {
        assert_eq!(
            a.db(|d| d.history.clone()),
            n.db(|d| d.history.clone()),
            "seed {seed}"
        );
        assert_eq!(
            a.db(|d| d.settings.clone()),
            n.db(|d| d.settings.clone()),
            "seed {seed}"
        );
    }
    // Settled: nothing keeps changing on its own.
    let seqs: Vec<u64> = nodes.iter().map(Node::seq).collect();
    for (x, y) in pairs {
        sync(&nodes[x], &nodes[y]);
    }
    assert_eq!(
        seqs,
        nodes.iter().map(Node::seq).collect::<Vec<_>>(),
        "seed {seed}"
    );
}

#[test]
fn random_edits_converge() {
    for seed in 0..25 {
        converge(seed, false);
    }
}

/// Also with replaced databases, broken replicas, collections switched off and
/// deaths before saving.
#[test]
fn random_edits_and_mishaps_converge() {
    for seed in 0..25 {
        converge(seed, true);
    }
}

#[test]
fn a_large_tree_travels_in_several_messages() {
    let (a, b) = joined();
    let outer = a.folder("outer", LocalParent::Bar);
    let inner = a.folder("inner", LocalParent::Key(outer));
    a.db(|d| {
        for i in 0..1300 {
            let url = format!("https://{i}.example/");
            d.add(LocalParent::Key(inner), &format!("t{i}"), &url, false);
        }
    });
    a.scan();
    // Stored again after their children, so they arrive in a later message.
    a.db(|d| {
        for r in d.tree.iter_mut().filter(|r| r.folder) {
            r.title.push('!');
        }
    });
    sync(&a, &b);
    let outline = a.db(|d| d.outline());
    assert_eq!(outline.len(), 1302);
    assert_eq!(outline, b.db(|d| d.outline()));
}

fn visit(n: &Node, name: &str, last: i64) {
    let url = format!("https://{name}.example/");
    n.db(|d| {
        d.history.insert(
            url.clone(),
            HistoryItem {
                url: url.clone(),
                title: name.into(),
                last,
                count: 1,
            },
        )
    });
}

fn without(history: bool, tabs: bool) -> Collections {
    Collections {
        history,
        tabs,
        ..Collections::default()
    }
}

fn saved(n: &Node) -> String {
    std::fs::read_to_string(n.dir.path().join("replica.json")).unwrap()
}

fn titles(n: &Node) -> Vec<String> {
    n.db(|d| d.history.values().map(|h| h.title.clone()).collect())
}

#[test]
fn history_switched_off_is_not_stored_sent_or_received() {
    let (a, b) = joined();
    let now = a.engine.now() as i64;
    visit(&a, "mine", now - 3000);
    visit(&b, "theirs", now - 3000);
    visit(&b, "gone", now - 3000);
    sync(&a, &b);
    b.db(|d| d.history.remove("https://gone.example/"));
    sync(&a, &b);
    assert!(saved(&a).contains("theirs.example"));

    a.engine.set_collections(without(false, true)).unwrap();
    let off = saved(&a);
    assert!(
        !off.contains("mine.example") && !off.contains("theirs.example"),
        "{off}"
    );
    let tombstones = |n: &Node| {
        let entries = n.engine.replica().entries;
        entries
            .values()
            .filter(|e| e.r.c == "history" && e.r.deleted())
            .count()
    };
    assert_eq!(tombstones(&a), 1, "earlier deletions still count");
    // The database is the user's; new visits stay out, both ways.
    assert_eq!(titles(&a), ["mine", "theirs"]);
    visit(&a, "private-now", now - 1000);
    visit(&b, "later", now - 1000);
    sync(&a, &b);
    assert!(!titles(&a).contains(&"later".to_string()));
    assert!(!titles(&b).contains(&"private-now".to_string()));
    assert!(!saved(&a).contains(".example/"), "{}", saved(&a));

    // A device paired now gets none, not even through this one.
    let c = Node::new("c");
    pair(&a, &c);
    sync(&a, &c);
    assert!(titles(&c).is_empty());
    assert!(!saved(&c).contains(r#""c":"history""#));

    // Clearing while off leaves nothing.
    a.db(|d| d.history.clear());
    sync(&a, &b);
    assert!(!saved(&a).contains(".example/"), "{}", saved(&a));
    assert!(titles(&b).contains(&"mine".to_string()));

    // On again: everything is fetched, also what came from here.
    a.engine.set_collections(Collections::default()).unwrap();
    sync(&a, &b);
    // ("private-now" was cleared before it was ever sent.)
    assert_eq!(titles(&a), ["later", "mine", "theirs"]);
}

#[test]
fn history_on_again_keeps_deletions_and_newer_visits() {
    let (a, b) = joined();
    let now = a.engine.now() as i64;
    visit(&a, "both", now - 9000);
    visit(&a, "removed", now - 9000);
    visit(&a, "offline", now - 9000);
    sync(&a, &b);
    // Deleted here and not yet sent.
    a.db(|d| d.history.remove("https://offline.example/"));
    a.scan();
    a.engine.set_collections(without(false, true)).unwrap();
    // Meanwhile b deletes one and visits another again.
    b.db(|d| d.history.remove("https://removed.example/"));
    visit(&b, "both", now - 1000);
    sync(&a, &b);
    a.engine.set_collections(Collections::default()).unwrap();
    sync(&a, &b);
    for n in [&a, &b] {
        let history = n.db(|d| d.history.clone());
        assert_eq!(
            history.keys().collect::<Vec<_>>(),
            ["https://both.example/"]
        );
        assert_eq!(history["https://both.example/"].last, now - 1000);
    }
}

#[test]
fn tabs_of_others_are_not_kept_while_tabs_are_off() {
    let (a, b) = joined();
    let tab = |name: &str| {
        vec![Tab {
            url: format!("https://{name}.example/"),
            title: name.into(),
        }]
    };
    a.db(|d| d.tabs = tab("tab-of-a"));
    b.db(|d| d.tabs = tab("tab-of-b"));
    sync(&a, &b);
    assert_eq!(a.engine.devices_tabs().len(), 1);
    a.engine.set_collections(without(true, false)).unwrap();
    assert!(a.engine.devices_tabs().is_empty());
    assert!(!saved(&a).contains("tab-of-b"));
    b.db(|d| d.tabs = tab("new-tab-of-b"));
    sync(&a, &b);
    assert!(!saved(&a).contains("tab-of-b"), "{}", saved(&a));
    // Our own are withdrawn there.
    assert!(b.engine.devices_tabs().is_empty());
    a.engine.set_collections(Collections::default()).unwrap();
    sync(&a, &b);
    assert_eq!(a.engine.devices_tabs()[0].tabs[0].title, "new-tab-of-b");
    assert_eq!(b.engine.devices_tabs()[0].tabs[0].title, "tab-of-a");
}

#[test]
fn a_fast_peer_clock_moves_ours_at_most_five_minutes() {
    let (a, b) = joined();
    a.bookmark("x");
    sync(&a, &b);
    let id = a.db(|d| d.tree[0].sync_id.clone().unwrap());
    let mut ahead = b.engine.replica().get("bookmarks", &id).unwrap().r.clone();
    ahead.t = hlc(b.engine.now() + DAY_MS - 60_000);
    ahead.d = "stranger".into();
    ahead.v["title"] = json!("from-the-future");
    let other = record("new_thing", "n", json!(1), &b);
    let mut far = other.clone();
    far.id = "m".into();
    far.t = ahead.t;
    inject(&b, &a, vec![ahead.clone(), far, other]);
    let limit = hlc(b.engine.now() + 5 * 60 * 1000) + 100;
    assert!(b.engine.replica().clock <= limit);
    // Editing it here still wins over the version from ahead.
    b.db(|d| d.tree[0].title = "edited".into());
    b.scan();
    let r = b.engine.replica().get("bookmarks", &id).unwrap().r.clone();
    assert_eq!(r.str("title"), "edited");
    assert!(r.t > ahead.t);
    assert!(b.engine.replica().clock <= limit);
}

#[test]
fn a_first_exchange_outdates_a_deletion_from_ahead() {
    let (a, b) = joined();
    a.bookmark("x");
    sync(&a, &b);
    let c = Node::new("c");
    c.bookmark("x");
    pair(&a, &c);
    c.scan();
    let id = c.engine.replica();
    let id = id.collection("bookmarks").next().unwrap().0.clone();
    c.db(|d| {
        if d.tree[0].sync_id.is_none() {
            d.tree[0].sync_id = Some(id.clone());
        }
    });
    let mut deletion = record("bookmarks", &id, Value::Null, &c);
    deletion.t = hlc(c.engine.now() + DAY_MS / 2);
    inject(&c, &a, vec![deletion.clone()]);
    let r = c.engine.replica().get("bookmarks", &id).unwrap().r.clone();
    assert!(!r.deleted() && r.t > deletion.t);
    assert_eq!(c.db(|d| d.urls().len()), 1);
}
