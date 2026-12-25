//! The JSON layer against a real engine on loopback that plays the computer.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use ferrite_sync::{
    BookmarkOp, Bookmarks, Changes, Collections, Engine, Folder, Host, Local, LocalParent, Options,
    SentPage, Service, Status, TreeBookmark,
};
use serde_json::{json, Value};

use super::{Callbacks, Sync};

fn options(listen: bool) -> Options {
    Options {
        port: 0,
        listen,
        loopback: true,
        ..Options::default()
    }
}

#[derive(Default)]
struct Data {
    bookmarks: Vec<(String, String)>,
    homepage: String,
    changes: Vec<Value>,
    wanted: Vec<Value>,
    statuses: Vec<Value>,
    broken: bool,
}

/// What the Kotlin side does, in memory.
struct Phone {
    data: Arc<Mutex<Data>>,
    pages: Mutex<Sender<String>>,
}

impl Callbacks for Phone {
    fn instance(&self) -> Result<String> {
        Ok("phone-database".into())
    }

    fn local(&self, want: &str) -> Result<String> {
        let mut data = self.data.lock().unwrap();
        data.wanted.push(serde_json::from_str(want)?);
        if data.broken {
            bail!("local threw an exception");
        }
        let rows: Vec<Value> = data
            .bookmarks
            .iter()
            .map(|(url, title)| json!({"url": url, "title": title}))
            .collect();
        Ok(json!({
            "bookmarks": {"Flat": rows},
            "history": [{"url": "https://visited.example/", "title": "Visited", "last": now(), "count": 2}],
            "settings": {"homepage": data.homepage},
            "tabs": [{"url": "https://open.example/", "title": "Open"}],
        })
        .to_string())
    }

    fn apply(&self, changes: &str) -> Result<()> {
        let changes: Value = serde_json::from_str(changes)?;
        let mut data = self.data.lock().unwrap();
        for op in changes["bookmarks"].as_array().into_iter().flatten() {
            if let Some(put) = op.get("Put") {
                let (url, title) = (put["url"].as_str().unwrap(), put["title"].as_str().unwrap());
                data.bookmarks.retain(|b| b.0 != url);
                data.bookmarks.push((url.into(), title.into()));
            } else {
                let url = op["Remove"]["url"].as_str().unwrap().to_string();
                data.bookmarks.retain(|b| b.0 != url);
            }
        }
        if let Some(home) = changes["settings"]["homepage"].as_str() {
            data.homepage = home.into();
        }
        data.changes.push(changes);
        Ok(())
    }

    fn received(&self, pages: &str) {
        let _ = self.pages.lock().unwrap().send(pages.into());
    }

    fn status(&self, status: &str) {
        let status = serde_json::from_str(status).unwrap();
        self.data.lock().unwrap().statuses.push(status);
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct Computer {
    rows: Mutex<Vec<TreeBookmark>>,
}

impl Host for Computer {
    fn instance(&self) -> Result<String> {
        Ok("computer-database".into())
    }

    fn local(&self, _: Collections) -> Result<Local> {
        Ok(Local {
            bookmarks: Bookmarks::Tree(self.rows.lock().unwrap().clone()),
            settings: [("homepage".to_string(), json!("https://home.example/"))].into(),
            ..Local::default()
        })
    }

    fn apply(&self, changes: &Changes) -> Result<()> {
        let mut rows = self.rows.lock().unwrap();
        for op in &changes.bookmarks {
            match op {
                BookmarkOp::Assign { key, id } => {
                    for r in rows.iter_mut().filter(|r| r.key == *key) {
                        r.sync_id = Some(id.clone());
                    }
                }
                BookmarkOp::Create {
                    id,
                    folder,
                    title,
                    url,
                } => {
                    let key = rows.iter().map(|r| r.key).max().unwrap_or(0) + 1;
                    rows.push(TreeBookmark {
                        key,
                        sync_id: Some(id.clone()),
                        parent: LocalParent::Other,
                        folder: *folder,
                        title: title.clone(),
                        url: url.clone(),
                    });
                }
                BookmarkOp::Update { id, title, url } => {
                    for r in rows.iter_mut().filter(|r| r.sync_id.as_ref() == Some(id)) {
                        r.title = title.clone();
                        r.url = url.clone();
                    }
                }
                BookmarkOp::Arrange { parent, children } => {
                    let parent = match parent {
                        Folder::Bar => LocalParent::Bar,
                        Folder::Other => LocalParent::Other,
                        Folder::Id(_) => continue,
                    };
                    for r in rows.iter_mut() {
                        if r.sync_id.as_ref().is_some_and(|id| children.contains(id)) {
                            r.parent = parent;
                        }
                    }
                }
                BookmarkOp::Delete { id } => rows.retain(|r| r.sync_id.as_ref() != Some(id)),
                BookmarkOp::Put { .. } | BookmarkOp::Remove { .. } => bail!("not a flat database"),
            }
        }
        Ok(())
    }

    fn received(&self, _: Vec<SentPage>) {}

    fn status(&self, _: Status) {}
}

struct Setup {
    computer: Service,
    computer_host: Arc<Computer>,
    phone: Sync,
    data: Arc<Mutex<Data>>,
    pages: Receiver<String>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

fn setup() -> Setup {
    let dirs = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let computer_host = Arc::new(Computer {
        rows: Mutex::new(vec![TreeBookmark {
            key: 1,
            sync_id: None,
            parent: LocalParent::Bar,
            folder: false,
            title: "From the computer".into(),
            url: "https://computer.example/".into(),
        }]),
    });
    let engine = Engine::open(dirs.0.path(), "Desk", "computer").unwrap();
    let computer = Service::start(Arc::new(engine), computer_host.clone(), options(true)).unwrap();
    let data = Arc::new(Mutex::new(Data::default()));
    let (send, pages) = channel();
    let host = Phone {
        data: data.clone(),
        pages: Mutex::new(send),
    };
    let phone = Sync::open(dirs.1.path(), "Pocket", Box::new(host), options(false)).unwrap();
    Setup {
        computer,
        computer_host,
        phone,
        data,
        pages,
        _dirs: dirs,
    }
}

fn call(sync: &Sync, method: &str, args: Value) -> Value {
    let answer: Value = serde_json::from_str(&sync.call(method, &args.to_string())).unwrap();
    assert!(answer.get("error").is_none(), "{method}: {answer}");
    answer["ok"].clone()
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn pairs_syncs_and_receives_a_page() {
    let s = setup();
    assert_eq!(call(&s.phone, "running", Value::Null), json!(false));
    let code = s.computer.start_pairing().unwrap().text;
    let peer = call(&s.phone, "pair", json!({ "code": code }));
    assert_eq!(peer["name"], "Desk");
    let id = peer["id"].as_str().unwrap().to_string();

    wait("the computer's bookmark and homepage", || {
        let data = s.data.lock().unwrap();
        data.bookmarks
            .iter()
            .any(|b| b.0 == "https://computer.example/")
            && data.homepage == "https://home.example/"
    });
    assert_eq!(s.data.lock().unwrap().wanted[0]["bookmarks"], true);
    wait("connected and synced", || {
        let peers = call(&s.phone, "peers", Value::Null);
        peers[0]["connected"] == true && peers[0]["last_sync"].as_i64().unwrap() > 0
    });
    // "synced" is told after the time of the sync is saved.
    for t in ["paired", "connected", "synced"] {
        wait(t, || {
            let data = s.data.lock().unwrap();
            data.statuses.iter().any(|s| s["type"] == t)
        });
    }

    // A page sent here.
    let me = s.computer.peers()[0].id.clone();
    s.computer
        .send_page(&me, "https://sent.example/", "Sent")
        .unwrap();
    let pages = s.pages.recv_timeout(Duration::from_secs(20)).unwrap();
    let pages: Vec<SentPage> = serde_json::from_str(&pages).unwrap();
    assert_eq!(pages[0].url, "https://sent.example/");
    assert_eq!(pages[0].from, id);

    // A change here reaches the computer.
    s.data
        .lock()
        .unwrap()
        .bookmarks
        .push(("https://phone.example/".into(), "Phone".into()));
    call(&s.phone, "local_changed", Value::Null);
    wait("the phone's bookmark on the computer", || {
        let rows = s.computer_host.rows.lock().unwrap();
        rows.iter().any(|r| r.url == "https://phone.example/")
    });
    wait("the phone's tabs on the computer", || {
        s.computer
            .devices_tabs()
            .iter()
            .any(|d| d.name == "Pocket" && d.tabs.len() == 1)
    });

    call(
        &s.phone,
        "send_page",
        json!({"to": id, "url": "https://back.example/", "title": "Back"}),
    );
    call(&s.phone, "sync_now", Value::Null);
    call(&s.phone, "stop", Value::Null);
    assert_eq!(call(&s.phone, "running", Value::Null), json!(false));
    // Peers and tabs are known without a service.
    assert_eq!(call(&s.phone, "peers", Value::Null)[0]["connected"], false);
    assert!(call(&s.phone, "devices_tabs", Value::Null).is_array());
    call(&s.phone, "forget", json!({ "id": id }));
    assert_eq!(call(&s.phone, "peers", Value::Null), json!([]));
}

#[test]
fn a_failing_database_changes_nothing_and_errors_are_reported() {
    let s = setup();
    for (method, args) in [
        ("nonsense", ""),
        ("pair", r#"{"code":"hello"}"#),
        ("pair", "{"),
        ("send_page", r#"{"to":"x","url":"javascript:1"}"#),
        ("forget", ""),
    ] {
        let answer: Value = serde_json::from_str(&s.phone.call(method, args)).unwrap();
        assert!(answer["error"].is_string(), "{method} {args}: {answer}");
    }
    s.data.lock().unwrap().broken = true;
    let code = s.computer.start_pairing().unwrap().text;
    let answer: Value =
        serde_json::from_str(&s.phone.call("pair", &json!({ "code": code }).to_string())).unwrap();
    assert!(answer["error"].is_string(), "{answer}");
    assert!(s.data.lock().unwrap().changes.is_empty());
}

#[test]
fn collections_are_kept() {
    let s = setup();
    assert_eq!(call(&s.phone, "collections", Value::Null)["history"], true);
    call(
        &s.phone,
        "set_collections",
        json!({"bookmarks": true, "history": false, "tabs": true, "settings": false}),
    );
    let c = call(&s.phone, "collections", Value::Null);
    assert_eq!(
        (c["history"].clone(), c["tabs"].clone()),
        (false.into(), true.into())
    );
}
