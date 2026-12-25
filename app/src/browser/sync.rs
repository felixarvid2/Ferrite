//! Sync between devices (crate `ferrite-sync`, design in `docs/SYNC.md`).
//!
//! **Threads.** The engine calls its host (`ferrite_core::sync_data::DbHost`)
//! with its own lock held. So the host never waits for the UI thread, and the
//! UI thread never calls the engine or the service: everything it wants done
//! goes to one worker thread over a channel, and the answers come back as
//! posted tasks that update the plain cache in [`Devices`].
//!
//! Nothing is started (no thread, no port) before a device is paired or the
//! user asks for a pairing code, and never in Ferrite-mcp. Private and AI
//! windows have no part in it, and AI clients cannot reach it: the commands
//! here are only answered to Ferrite's own pages.

use super::{api, tabs, window, with_state, workspaces, State, TabId, WinId};
use crate::engine;
use anyhow::{bail, Context, Result};
use cef::*;
use ferrite_core::i18n::{tf, tr};
use ferrite_core::sync_data::{
    changes_browsing, shared_settings, Applied, DbHost, Events, Snapshot,
};
use ferrite_mcp::edition::MCP_EDITION;
use ferrite_sync::{
    Collections, DeviceTabs, Engine, Options, PeerInfo, SentPage, Service, Status, Tab,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The longest a quit waits for connections to be closed.
const STOP_WAIT: Duration = Duration::from_millis(1500);
/// Changes are reported to the worker at most this often.
const GATHER_MS: i64 = 500;
const MAX_URL: usize = 4096;
/// Entries in a "Send to device" menu.
pub const MOST_TARGETS: usize = 32;
/// Pages from other devices taken at a time, and kept waiting in tabs that
/// have not been shown.
const MOST_RECEIVED: usize = 50;

/// Closed at quit: nothing is posted to the UI thread after that.
static POSTING: Mutex<bool> = Mutex::new(true);

enum Cmd {
    /// Local data changed.
    Changed,
    PairStart,
    PairCancel,
    Pair(String),
    Forget(String),
    Collections(Collections),
    Now,
    Send {
        to: String,
        url: String,
        title: String,
    },
    Status(Status),
    Stop(mpsc::Sender<()>),
}

/// What the engine knows, as last reported by the worker.
#[derive(Default, PartialEq)]
struct Known {
    peers: Vec<PeerInfo>,
    tabs: Vec<DeviceTabs>,
    collections: Collections,
}

struct Code {
    text: String,
    /// The same as a picture.
    svg: String,
    expires: SystemTime,
}

/// The UI thread's side of sync.
#[derive(Default)]
pub struct Devices {
    worker: Option<mpsc::Sender<Cmd>>,
    snapshot: Arc<Mutex<Snapshot>>,
    known: Known,
    code: Option<Code>,
    /// A code from another computer is being tried.
    pairing: bool,
    error: Option<String>,
    change_queued: bool,
    /// Tabs with received pages that have not been loaded yet.
    waiting: HashSet<TabId>,
}

impl Devices {
    fn snapshot(&self) -> MutexGuard<'_, Snapshot> {
        self.snapshot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, cmd: Cmd) -> Result<()> {
        self.worker
            .as_ref()
            .and_then(|w| w.send(cmd).ok())
            .context(tr("Sync is not running"))
    }

    fn name_of(&self, id: &str) -> Option<&str> {
        let peer = self.known.peers.iter().find(|p| p.id == id);
        peer.map(|p| p.name.as_str()).or_else(|| {
            let seen = self.known.tabs.iter().find(|d| d.id == id);
            seen.map(|d| d.name.as_str())
        })
    }

    /// Paired devices, then those only heard of through one of them.
    fn devices(&self) -> Vec<(String, String)> {
        let peers = self.known.peers.iter().map(|p| (&p.id, &p.name));
        let others = self
            .known
            .tabs
            .iter()
            .filter(|d| !self.known.peers.iter().any(|p| p.id == d.id))
            .map(|d| (&d.id, &d.name));
        peers
            .chain(others)
            .take(MOST_TARGETS)
            .map(|(id, name)| (id.clone(), name.clone()))
            .collect()
    }
}

/// Run `f` with the state on the UI thread. Never waits.
fn post(f: impl FnOnce(&mut State) + Send + 'static) {
    let open = POSTING.lock().unwrap_or_else(PoisonError::into_inner);
    if *open {
        engine::post_ui(move || {
            with_state(f);
        });
    }
}

/// Is any device paired? Read from the engine's file, so that nothing has to
/// be started to find out.
fn paired_before(dir: &Path) -> bool {
    std::fs::read(dir.join("peers.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|v| v["peers"].as_array().is_some_and(|p| !p.is_empty()))
}

/// At startup, once the windows are there.
pub fn start(s: &mut State) {
    if !MCP_EDITION && paired_before(&s.paths.root.join("sync")) {
        ensure(s);
    }
}

/// Start the worker if it is not running.
fn ensure(s: &mut State) {
    if MCP_EDITION || s.sync.worker.is_some() {
        return;
    }
    let settings = s.settings.clone();
    let open = open_tabs(s);
    {
        let mut snapshot = s.sync.snapshot();
        snapshot.set_settings(&settings);
        snapshot.set_tabs(open);
    }
    let (tx, rx) = mpsc::channel();
    let dir = s.paths.root.join("sync");
    let database = s.paths.database.clone();
    let snapshot = s.sync.snapshot.clone();
    let events = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("sync-worker".into())
        .spawn(move || worker(dir, database, snapshot, events, rx));
    match spawned {
        Ok(_) => s.sync.worker = Some(tx),
        Err(e) => tracing::warn!("sync: no worker thread: {e}"),
    }
}

/// Tell the engine that something synced may have changed.
pub fn changed(s: &mut State) {
    if s.sync.worker.is_none() || s.sync.change_queued {
        return;
    }
    s.sync.change_queued = true;
    engine::post_local_delayed(GATHER_MS, || {
        with_state(|s| {
            s.sync.change_queued = false;
            let _ = s.sync.send(Cmd::Changed);
        });
    });
}

pub fn settings_changed(s: &mut State) {
    let settings = s.settings.clone();
    if s.sync.snapshot().set_settings(&settings) {
        changed(s);
    }
}

/// The open tabs that other devices may see: web pages of normal windows, in
/// all their workspaces but those with logins of their own.
fn open_tabs(s: &State) -> Vec<Tab> {
    s.windows
        .values()
        .filter(|w| !w.private && w.ai.is_none())
        .flat_map(|w| w.all_tabs())
        .filter_map(|id| s.tabs.get(&id))
        .filter(|t| !t.closing && !workspaces::own_logins(s, t.workspace))
        // In reader view, `url` is still the page's own address.
        .filter(|t| is_web(&t.url))
        .map(|t| Tab {
            url: t.url.clone(),
            title: t.title.clone(),
        })
        .collect()
}

pub fn tabs_changed(s: &mut State) {
    // Windows closing at quit keep their tabs, here as in the session.
    if s.sync.worker.is_none() || s.session_frozen {
        return;
    }
    let open = open_tabs(s);
    if s.sync.snapshot().set_tabs(open) {
        changed(s);
    }
}

fn is_web(url: &str) -> bool {
    url.len() <= MAX_URL
        && url::Url::parse(url)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
}

// ---------------------------------------------------------------- the worker

struct UiEvents(mpsc::Sender<Cmd>);

impl Events for UiEvents {
    fn applied(&self, what: Applied) {
        post(move |s| applied(s, what));
    }

    fn received(&self, pages: Vec<SentPage>) {
        post(move |s| received(s, pages));
    }

    fn status(&self, status: Status) {
        // The worker asks the engine; this thread may be inside it.
        let _ = self.0.send(Cmd::Status(status));
    }
}

fn device_name() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is writable for the length given, and one byte more
    // stays zero so that the name is terminated.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } == 0;
    let name = buf.split(|&b| b == 0).next().unwrap_or_default();
    let name = String::from_utf8_lossy(name).trim().to_string();
    if ok && !name.is_empty() {
        name
    } else {
        "Computer".into()
    }
}

fn options() -> Options {
    #[cfg_attr(not(debug_assertions), allow(unused_mut))]
    let mut options = Options::default();
    // Two instances on one computer, for tests. Not in release builds.
    #[cfg(debug_assertions)]
    if std::env::var("FERRITE_SYNC_LOOPBACK").is_ok_and(|v| v == "1") {
        options.loopback = true;
        if let Some(port) = std::env::var("FERRITE_SYNC_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
        {
            options.port = port;
        }
    }
    options
}

fn open(
    dir: &Path,
    database: &Path,
    snapshot: Arc<Mutex<Snapshot>>,
    events: mpsc::Sender<Cmd>,
) -> Result<(Arc<Engine>, Service)> {
    let engine = Arc::new(Engine::open(dir, &device_name(), "computer")?);
    let host = DbHost::new(database, snapshot, Box::new(UiEvents(events)))?;
    let service = Service::start(engine.clone(), Arc::new(host), options())?;
    Ok((engine, service))
}

fn worker(
    dir: PathBuf,
    database: PathBuf,
    snapshot: Arc<Mutex<Snapshot>>,
    events: mpsc::Sender<Cmd>,
    commands: mpsc::Receiver<Cmd>,
) {
    let (engine, service) = match open(&dir, &database, snapshot, events) {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!("sync could not start: {e:#}");
            post(|s| {
                s.sync.worker = None;
                s.sync.pairing = false;
                s.sync.error = Some(tr("Sync could not start. See the log.").into());
            });
            return;
        }
    };
    let mut last = Known::default();
    loop {
        match commands.recv_timeout(Duration::from_secs(2)) {
            Ok(Cmd::Stop(done)) => {
                service.stop();
                let _ = done.send(());
                return;
            }
            Ok(cmd) => run(&service, cmd),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let known = Known {
            peers: service.peers(),
            tabs: service.devices_tabs(),
            collections: engine.collections(),
        };
        if known != last {
            last = Known {
                peers: known.peers.clone(),
                tabs: known.tabs.clone(),
                collections: known.collections,
            };
            post(move |s| s.sync.known = known);
        }
    }
}

/// What the user is told when something they asked for failed. The engine's own
/// words go to the log.
fn friendly(e: &anyhow::Error) -> &'static str {
    let text = e.to_string();
    if text.starts_with("connecting to") {
        tr(
            "Could not reach the other computer. Check that both are on the same network \
            and that the code is still shown there.",
        )
    } else if text == "the code was refused" {
        tr("The other computer did not accept the code. Show a new one there and try again.")
    } else if text == "not a Ferrite pairing code" || text == "no usable address in the code" {
        tr("That is not a Ferrite pairing code")
    } else if text == "this is this device's own code" {
        tr("That is this computer's own code")
    } else {
        tr("Sync had a problem. See the log.")
    }
}

fn failed(what: &str, e: anyhow::Error) {
    tracing::warn!("sync: {what}: {e:#}");
    let text = friendly(&e);
    post(move |s| s.sync.error = Some(text.into()));
}

fn picture(text: &str) -> Result<String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(text.as_bytes())?;
    // Black on white whatever the theme, with the quiet zone around it.
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(264, 264)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build())
}

fn run(service: &Service, cmd: Cmd) {
    match cmd {
        Cmd::Changed => service.local_changed(),
        Cmd::Now => service.sync_now(),
        Cmd::PairStart => {
            let code = service.start_pairing().and_then(|code| {
                Ok(Code {
                    svg: picture(&code.text)?,
                    text: code.text,
                    expires: code.expires,
                })
            });
            match code {
                Ok(code) => post(move |s| {
                    s.sync.code = Some(code);
                    s.sync.error = None;
                }),
                Err(e) => failed("showing a code", e),
            }
        }
        Cmd::PairCancel => {
            service.cancel_pairing();
            post(|s| s.sync.code = None);
        }
        Cmd::Pair(code) => {
            let result = service.pair(&code);
            post(|s| s.sync.pairing = false);
            match result {
                Ok(_) => post(|s| s.sync.error = None),
                Err(e) => failed("pairing", e),
            }
        }
        Cmd::Forget(id) => {
            if let Err(e) = service.forget(&id) {
                failed("removing a device", e);
            }
        }
        Cmd::Collections(collections) => {
            if let Err(e) = service.set_collections(collections) {
                failed("saving the choice", e);
            }
        }
        Cmd::Send { to, url, title } => {
            if let Err(e) = service.send_page(&to, &url, &title) {
                failed("sending a page", e);
            }
        }
        Cmd::Status(status) => match status {
            Status::Paired(_) => post(|s| {
                s.sync.code = None;
                s.sync.error = None;
                changed(s);
            }),
            Status::ClockSkew(id) => post(move |s| {
                let text = match s.sync.name_of(&id) {
                    Some(name) => tf(
                        "{name} could not connect: its clock and this computer's differ by more than an hour",
                        &[("name", &name)],
                    ),
                    None => tr("Sync had a problem. See the log.").into(),
                };
                s.sync.error = Some(text);
            }),
            Status::Synced(_) => post(|s| {
                if s.sync.code.is_none() {
                    s.sync.error = None;
                }
            }),
            Status::Error(e) => {
                tracing::warn!("sync: {e}");
                post(|s| s.sync.error = Some(tr("Sync had a problem. See the log.").into()));
            }
            Status::Connected(_) | Status::Disconnected(_) => {}
        },
        Cmd::Stop(_) => {}
    }
}

/// At quit: close the connections, without ever hanging on them.
pub fn shutdown() {
    let worker = with_state(|s| s.sync.worker.take()).flatten();
    *POSTING.lock().unwrap_or_else(PoisonError::into_inner) = false;
    let Some(worker) = worker else { return };
    let (done, stopped) = mpsc::channel();
    if worker.send(Cmd::Stop(done)).is_ok() && stopped.recv_timeout(STOP_WAIT).is_err() {
        tracing::warn!("sync did not stop in time");
    }
}

// ---------------------------------------------------------------- what arrives

/// Another device's changes are in the database (or waiting in the snapshot).
fn applied(s: &mut State, what: Applied) {
    if what.settings {
        let before = shared_settings(&s.settings);
        let incoming = s.sync.snapshot().incoming();
        for (key, value) in incoming {
            // One at a time: a value this version cannot store leaves the
            // others.
            let patch = serde_json::Map::from_iter([(key.clone(), value)]);
            if let Err(e) = api::apply_settings(s, &Value::Object(patch)) {
                tracing::warn!("sync: setting {key} not taken over: {e:#}");
            }
        }
        // Once for all of them.
        if changes_browsing(&before, &shared_settings(&s.settings)) {
            if let Some(win) = normal_window(s) {
                let text = tr("Another device changed your search engine, home page or blocking");
                toast(s, win, text);
            }
        }
    }
    if what.bookmarks {
        s.mark_all_dirty();
    }
    // Ferrite's own pages that are open read their data again.
    let changed = json!({
        "bookmarks": what.bookmarks,
        "history": what.history,
        "settings": what.settings,
    });
    let code = format!("window.ferriteSync && window.ferriteSync({changed});");
    let frames: Vec<_> = s
        .tabs
        .values()
        .filter(|t| t.url.starts_with("ferrite:"))
        .filter_map(|t| t.main_frame())
        .collect();
    for frame in frames {
        frame.execute_java_script(
            Some(&crate::engine::cef_str(&code)),
            Some(&crate::engine::cef_str("")),
            0,
        );
    }
}

/// The window a page from another device opens in.
fn normal_window(s: &State) -> Option<WinId> {
    let normal = |w: &WinId| {
        s.windows
            .get(w)
            .is_some_and(|w| !w.private && w.ai.is_none() && !w.closing)
    };
    s.last_window_focus
        .filter(normal)
        .or_else(|| s.windows.keys().copied().find(normal))
}

fn toast(s: &State, win: WinId, text: &str) {
    s.ui_call(win, "toast", &json!(text));
}

/// The newest `room` web pages, oldest first.
fn newest(mut pages: Vec<SentPage>, room: usize) -> Vec<SentPage> {
    pages.retain(|p| is_web(&p.url));
    pages.sort_by_key(|p| p.at);
    let extra = pages.len().saturating_sub(room);
    if extra > 0 {
        tracing::warn!("sync: {extra} received pages too many were dropped");
        pages.drain(..extra);
    }
    pages
}

/// Pages sent here: each in a background tab that loads when it is first shown.
fn received(s: &mut State, pages: Vec<SentPage>) {
    // No window at all: the browser is on its way out.
    if s.windows.is_empty() {
        return;
    }
    let tabs = &s.tabs;
    s.sync
        .waiting
        .retain(|id| tabs.get(id).is_some_and(|t| t.view.is_none()));
    let pages = newest(pages, MOST_RECEIVED.saturating_sub(s.sync.waiting.len()));
    let Some(from) = pages.last().map(|p| p.from.clone()) else {
        return;
    };
    let text = match s.sync.name_of(&from) {
        Some(name) => tf("Page from {name}", &[("name", &name)]),
        None => tr("Page from another device").to_string(),
    };
    match normal_window(s) {
        Some(win) => {
            for page in pages {
                let opts = tabs::NewTab {
                    background: true,
                    lazy: true,
                    title: page.title,
                    ..Default::default()
                };
                let tab = tabs::new_tab(s, win, &page.url, opts);
                s.sync.waiting.extend(tab);
            }
            toast(s, win, &text);
        }
        None => {
            // A new tab page in front, the received ones waiting behind it.
            let mut init = window::WindowInit::normal(Vec::new());
            init.tabs.extend(pages.into_iter().map(|p| window::TabInit {
                url: p.url,
                title: p.title,
                pinned: false,
                group: None,
            }));
            let Some(win) = window::open_window(s, init) else {
                return;
            };
            if let Some(w) = s.windows.get(&win) {
                let lazy = w.all_tabs().into_iter();
                let lazy = lazy.filter(|id| s.tabs.get(id).is_some_and(|t| t.view.is_none()));
                s.sync.waiting.extend(lazy.collect::<Vec<_>>());
            }
            // Its toolbar is not loaded yet.
            engine::post_local_delayed(1500, move || {
                with_state(|s| toast(s, win, &text));
            });
        }
    }
}

// ---------------------------------------------------------------- sending

/// Where the page at `url` in `win` can be sent: (id, name). Empty in private
/// and AI windows and for anything that is not a web page.
pub fn targets(s: &State, win: WinId, url: &str) -> Vec<(String, String)> {
    let normal = s
        .windows
        .get(&win)
        .is_some_and(|w| !w.private && w.ai.is_none());
    if MCP_EDITION || !normal || !is_web(url) {
        return Vec::new();
    }
    s.sync.devices()
}

/// Devices to list in the menu: the window is normal and a device is paired.
pub fn has_devices(s: &State, win: WinId) -> bool {
    let normal = s
        .windows
        .get(&win)
        .is_some_and(|w| !w.private && w.ai.is_none());
    !MCP_EDITION && normal && !s.sync.known.peers.is_empty()
}

fn send_page(s: &mut State, win: WinId, to: &str, url: &str, title: &str) -> Result<()> {
    if !targets(s, win, url).iter().any(|(id, _)| id == to) {
        bail!(tr("This page cannot be sent there"));
    }
    s.sync.send(Cmd::Send {
        to: to.into(),
        url: url.into(),
        title: title.into(),
    })?;
    let name = s.sync.name_of(to).unwrap_or("the device").to_string();
    let connected = s.sync.known.peers.iter().any(|p| p.id == to && p.connected);
    let text = if connected {
        tf("Sent to {name}", &[("name", &name)])
    } else {
        tf("Will be sent when {name} is reachable", &[("name", &name)])
    };
    toast(s, win, &text);
    Ok(())
}

/// Send a tab's page (from a menu).
pub fn send_tab(s: &mut State, tab: TabId, to: &str) {
    let Some(t) = s.tabs.get(&tab) else { return };
    let (win, url, title) = (t.win, t.url.clone(), t.title.clone());
    if let Err(e) = send_page(s, win, to, &url, &title) {
        tracing::warn!("sync: {e:#}");
    }
}

// ---------------------------------------------------------------- the pages

fn millis(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn state(s: &mut State) -> Value {
    if s.sync
        .code
        .as_ref()
        .is_some_and(|c| c.expires <= SystemTime::now())
    {
        s.sync.code = None;
    }
    let d = &s.sync;
    json!({
        "available": !MCP_EDITION,
        "devices": d.known.peers.iter().map(|p| json!({
            "id": p.id, "name": p.name, "kind": p.kind,
            "connected": p.connected, "last_sync": p.last_sync,
        })).collect::<Vec<_>>(),
        "tabs": d.known.tabs,
        "collections": d.known.collections,
        "code": d.code.as_ref().map(|c| json!({
            "text": c.text, "svg": c.svg, "expires": millis(c.expires),
        })),
        "pairing": d.pairing,
        "error": d.error,
    })
}

/// The `sync_*` commands of Ferrite's own pages.
pub fn handle(s: &mut State, win: WinId, command: &str, args: &Value) -> Result<Value> {
    if MCP_EDITION || s.windows.get(&win).is_none_or(|w| w.ai.is_some()) {
        bail!("Sync is not available here");
    }
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .with_context(|| format!("missing string argument '{key}'"))
    };
    Ok(match command {
        "sync_state" => state(s),
        "sync_pair_start" => {
            ensure(s);
            s.sync.error = None;
            s.sync.send(Cmd::PairStart)?;
            Value::Null
        }
        "sync_pair_cancel" => {
            s.sync.code = None;
            // Nothing to cancel if nothing runs.
            let _ = s.sync.send(Cmd::PairCancel);
            Value::Null
        }
        "sync_pair_with" => {
            let code = text("code")?.trim();
            if code.len() > 1024 || !code.starts_with("ferrite-sync:1?") {
                bail!(tr("That is not a Ferrite pairing code"));
            }
            if s.sync.pairing {
                bail!(tr("Pairing is already in progress"));
            }
            ensure(s);
            s.sync.error = None;
            s.sync.send(Cmd::Pair(code.into()))?;
            s.sync.pairing = true;
            Value::Null
        }
        "sync_forget" => {
            let id = text("id")?;
            if !s.sync.known.peers.iter().any(|p| p.id == id) {
                bail!("Unknown device");
            }
            s.sync.send(Cmd::Forget(id.into()))?;
            Value::Null
        }
        "sync_collections" => {
            let flag = |key: &str| {
                args.get(key)
                    .and_then(Value::as_bool)
                    .with_context(|| format!("missing boolean argument '{key}'"))
            };
            let collections = Collections {
                bookmarks: flag("bookmarks")?,
                history: flag("history")?,
                tabs: flag("tabs")?,
                settings: flag("settings")?,
            };
            s.sync.send(Cmd::Collections(collections))?;
            s.sync.known.collections = collections;
            Value::Null
        }
        "sync_now" => {
            s.sync.send(Cmd::Now)?;
            Value::Null
        }
        "sync_send" => {
            let to = text("to")?;
            let active = s.active_tab(win).and_then(|t| s.tabs.get(&t));
            let url = args.get("url").and_then(Value::as_str);
            let title = args.get("title").and_then(Value::as_str);
            let (url, title) = match url {
                Some(url) => (url.to_string(), title.unwrap_or_default().to_string()),
                None => {
                    let tab = active.context("no tab")?;
                    (tab.url.clone(), tab.title.clone())
                }
            };
            send_page(s, win, to, &url, &title)?;
            Value::Null
        }
        other => bail!("unknown command '{other}'"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_received_pages_are_taken() {
        let page = |at: i64, url: &str| SentPage {
            from: "d".into(),
            url: url.into(),
            title: String::new(),
            at,
        };
        let mut pages: Vec<SentPage> = (0..60)
            .rev()
            .map(|i| page(i, &format!("https://{i}.example/")))
            .collect();
        pages.push(page(99, "file:///etc/passwd"));
        let taken = newest(pages.clone(), MOST_RECEIVED);
        assert_eq!(taken.len(), 50);
        assert_eq!((taken[0].at, taken[49].at), (10, 59));
        assert!(newest(pages, 0).is_empty());
    }
}
