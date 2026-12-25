//! The line between Ferrite and the extensions' background workers.
//!
//! A Chrome window tells extensions about tabs, shows their button, badge and
//! context menu entries, and gives them the clicks. Ferrite's windows are not
//! Chrome windows, so all of that goes through here:
//!
//! - One page of Ferrite's own (the toolbar of a window, [`host`]) has DevTools
//!   watch for workers and attaches to those of the user's extensions. Each
//!   gets `extension_shim.js` ([`greet`]). Being attached to
//!   also keeps a worker from being stopped when idle.
//! - The shim calls the binding `__ferrite` with JSON ([`heard`]); Ferrite calls
//!   the shim's `hear` ([`tell`]). Whose message it is follows from the DevTools
//!   session, never from what it says.
//! - After each change the workers get the list of tabs ([`tell_tabs`]): ids and
//!   positions, no addresses. The shim asks Chromium for those, which knows
//!   what the extension may see.
//! - An extension chosen by the user gets Chrome's `activeTab` for that page
//!   ([`grant`]). Chromium cannot be told about it, so [`inject`] runs the code.

use super::{cdp, extensions, later, scheme, tabs, window, workspaces, State, TabId, WinId};
use crate::engine;
use cef::*;
use ferrite_core::extension_ui::{Button, Click, Kind, Menus, Shortcut, Shown};
use ferrite_core::extensions::{is_page_of, may_open, page_url, Extension};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

const SHIM: &str = include_str!("extension_shim.js");
/// What the shim calls.
const BINDING: &str = "__ferrite";
const HEAR: &str = "globalThis[Symbol.for('ferrite.extension')]?.hear";
/// Largest DevTools message looked at (code for a page is the largest).
const MAX_MESSAGE: usize = 2 * 1024 * 1024;
/// How long a click waits for a worker that has to start.
const WAKE_MS: i64 = 10_000;

/// Who is spoken with.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ear {
    /// A worker, by its DevTools session.
    Worker(String),
    /// The popup, by its browser.
    Popup(i32),
}

#[derive(Default)]
pub struct Hub {
    /// The window whose toolbar page holds the DevTools session.
    host: Option<WinId>,
    pub buttons: HashMap<String, Button>,
    pub menus: Menus,
    save_scheduled: bool,
    draw_scheduled: bool,
    /// Pages (site) in tabs where the user has chosen an extension.
    grants: HashMap<String, HashMap<TabId, String>>,
    /// What each listener and each toolbar was told last.
    told: HashMap<Ear, Value>,
    drawn: HashMap<WinId, Value>,
    /// Numbered messages that no worker has said it got.
    waiting: HashMap<String, Vec<(u64, Value)>>,
    sent: u64,
    salt: RandomState,
}

struct Worker {
    extension: String,
    target: String,
}

thread_local! {
    // DevTools messages arrive in CEF's callbacks, where the state is out of reach.
    static HOST: Cell<Option<i32>> = const { Cell::new(None) };
    static WORKERS: RefCell<HashMap<String, Worker>> = RefCell::new(HashMap::new());
    static SHORTCUTS: RefCell<Vec<Shortcut>> = const { RefCell::new(Vec::new()) };
    /// Chromium's number for the tab in each browser.
    static NUMBERS: RefCell<HashMap<i32, i64>> = RefCell::new(HashMap::new());
}

// ----------------------------------------------------- tabs' numbers ------

/// A browser has just been created. Chromium numbers tabs one after another
/// and keeps the last number in a preference, so right now it is this one's.
pub fn number(browser_id: i32) {
    if ferrite_mcp::edition::MCP_EDITION {
        return;
    }
    let name = engine::cef_str("session_id_generator_last_value");
    let last = preference_manager_get_global()
        .and_then(|m| m.preference(Some(&name)))
        .and_then(|v| engine::from_userfree(&v.string()).parse().ok());
    if let Some(last) = last {
        NUMBERS.with(|n| n.borrow_mut().insert(browser_id, last));
    }
}

pub fn number_of(browser_id: i32) -> Option<i64> {
    NUMBERS.with(|n| n.borrow().get(&browser_id).copied())
}

fn tab_number(s: &State, tab: TabId) -> Option<i64> {
    number_of(s.tabs.get(&tab)?.browser.as_ref()?.identifier())
}

/// The tab with this number, if extensions may know of it.
fn numbered(s: &State, number: i64) -> Option<TabId> {
    s.tabs
        .values()
        .filter(|t| !t.closing && extensions::serves(s, t.win))
        .filter(|t| !workspaces::own_logins(s, t.workspace))
        .find(|t| tab_number(s, t.id) == Some(number))
        .map(|t| t.id)
}

// ---------------------------------------------------- the connection ------

/// The list of extensions has changed (or was read for the first time).
pub fn list_changed(s: &mut State) {
    let list = &s.extensions.list;
    let ids: HashSet<&str> = list.iter().map(|e| e.id.as_str()).collect();
    let hub = &mut s.extensions.hub;
    hub.buttons.retain(|id, _| ids.contains(id.as_str()));
    hub.grants.retain(|id, _| ids.contains(id.as_str()));
    let before = hub.menus.clone();
    hub.menus
        .keep(list.iter().map(|e| (e.id.as_str(), e.version.as_str())));
    if hub.menus != before {
        save_menus(s);
    }
    host(s);
}

pub fn set_shortcuts(list: Vec<Shortcut>) {
    SHORTCUTS.with(|s| *s.borrow_mut() = list);
}

/// See to it that a window listens, if there is anything to listen to.
pub fn host(s: &mut State) {
    let browser = |s: &State, win: WinId| s.windows.get(&win).and_then(|w| w.ui_browser.clone());
    if s.extensions
        .hub
        .host
        .is_some_and(|w| browser(s, w).is_some())
        || s.extensions.list.is_empty()
    {
        return;
    }
    let found = s
        .windows
        .keys()
        .copied()
        .find(|w| extensions::serves(s, *w) && browser(s, *w).is_some());
    let hub = &mut s.extensions.hub;
    hub.host = found;
    hub.told.retain(|ear, _| matches!(ear, Ear::Popup(_)));
    WORKERS.with(|w| w.borrow_mut().clear());
    let Some(mut browser) = found.and_then(|w| browser(s, w)) else {
        HOST.with(|h| h.set(None));
        return;
    };
    HOST.with(|h| h.set(Some(browser.identifier())));
    tracing::debug!("listening for workers");
    cdp::ensure(&mut browser);
    cdp::send(
        &mut browser,
        "Target.setDiscoverTargets",
        json!({ "discover": true }),
    );
    cdp::send(&mut browser, "ServiceWorker.enable", json!({}));
}

fn host_browser(s: &State) -> Option<Browser> {
    s.windows.get(&s.extensions.hub.host?)?.ui_browser.clone()
}

/// A browser is gone (UI thread, without the state).
pub fn closed(browser_id: i32) {
    NUMBERS.with(|n| n.borrow_mut().remove(&browser_id));
    if HOST.with(|h| h.get()) == Some(browser_id) {
        HOST.with(|h| h.set(None));
        WORKERS.with(|w| w.borrow_mut().clear());
        later(|s| {
            s.extensions.hub.host = None;
            host(s);
        });
    }
}

/// A raw DevTools message. True if it was for a worker, which CEF's own parser
/// does not know about. Runs in CEF's observer callback.
pub fn on_message(browser: Option<&mut Browser>, message: &[u8]) -> bool {
    let Some(browser_id) = browser.map(|b| b.identifier()) else {
        return false;
    };
    let host = HOST.with(|h| h.get()) == Some(browser_id);
    let popup = extensions::is_popup(browser_id);
    if !(host || popup) || message.len() > MAX_MESSAGE {
        return false;
    }
    let Ok(mut message) = serde_json::from_slice::<Value>(message) else {
        return false;
    };
    let mut params = message
        .get_mut("params")
        .map(Value::take)
        .unwrap_or_default();
    let text = |v: &Value, path: &str| v.pointer(path).and_then(Value::as_str).map(str::to_string);
    let session = text(&message, "/sessionId");
    match message.get("method").and_then(Value::as_str) {
        Some("Target.targetCreated") if host => {
            if text(&params, "/targetInfo/type").as_deref() == Some("service_worker") {
                if let (Some(target), Some(extension)) = (
                    text(&params, "/targetInfo/targetId"),
                    owner(&params["targetInfo"]["url"]),
                ) {
                    tracing::debug!("worker of {extension}");
                    // Not from here: Chromium is telling its observers.
                    later(move |s| attach(s, &extension, &target));
                }
            }
            false
        }
        Some("Target.attachedToTarget") if host => {
            let (Some(session), Some(target), Some(extension)) = (
                text(&params, "/sessionId"),
                text(&params, "/targetInfo/targetId"),
                owner(&params["targetInfo"]["url"]),
            ) else {
                return true;
            };
            WORKERS.with(|w| {
                let worker = Worker { extension, target };
                w.borrow_mut().insert(session.clone(), worker);
            });
            later(move |s| greet(s, &session));
            true
        }
        Some("Target.detachedFromTarget") if host => {
            if let Some(session) = text(&params, "/sessionId") {
                WORKERS.with(|w| w.borrow_mut().remove(&session));
                later(move |s| {
                    s.extensions.hub.told.remove(&Ear::Worker(session));
                });
            }
            true
        }
        // The worker has stopped (it does so only if it crashes or is told to).
        Some("Runtime.executionContextsCleared") if session.is_some() => {
            later(move |s| again(s, &session.unwrap_or_default()));
            true
        }
        Some("Runtime.bindingCalled") => {
            let ear = match &session {
                Some(session) => Ear::Worker(session.clone()),
                None => Ear::Popup(browser_id),
            };
            if text(&params, "/name").as_deref() == Some(BINDING) {
                let said = params["payload"].take();
                let said = said.as_str().and_then(|t| serde_json::from_str(t).ok());
                if let Some(said) = said {
                    later(move |s| heard(s, ear, said));
                }
            }
            true
        }
        _ => session.is_some(),
    }
}

/// The extension that a page or worker belongs to.
fn owner(url: &Value) -> Option<String> {
    let url = url::Url::parse(url.as_str()?).ok()?;
    let id = url.host_str()?;
    (url.scheme() == "chrome-extension" && ferrite_core::extensions::is_id(id))
        .then(|| id.to_string())
}

fn attach(s: &mut State, extension: &str, target: &str) {
    if extensions::find(s, extension).is_none() {
        // One that has just been installed, or a part of Chromium.
        extensions::refresh(s);
        if extensions::find(s, extension).is_none() {
            return;
        }
    }
    if let Some(mut browser) = host_browser(s) {
        let to = json!({ "targetId": target, "flatten": true });
        cdp::send(&mut browser, "Target.attachToTarget", to);
    }
}

/// Attach anew, so that the shim again is there before the extension's code.
fn again(s: &mut State, session: &str) {
    let worker = WORKERS.with(|w| w.borrow_mut().remove(session));
    let (Some(worker), Some(mut browser)) = (worker, host_browser(s)) else {
        return;
    };
    s.extensions.hub.told.remove(&Ear::Worker(session.into()));
    let this = json!({ "sessionId": session });
    cdp::send(&mut browser, "Target.detachFromTarget", this);
    attach(s, &worker.extension, &worker.target);
}

/// Put the shim into a worker that Ferrite is now attached to.
fn greet(s: &mut State, session: &str) {
    let extension = WORKERS.with(|w| w.borrow().get(session).map(|w| w.extension.clone()));
    let (Some(extension), Some(mut browser)) = (
        extension.and_then(|e| extensions::find(s, &e).cloned()),
        host_browser(s),
    ) else {
        return;
    };
    tracing::debug!("greeting the worker of {}", extension.id);
    let now = tabs_for(s, &extension.id);
    let script = shim(&extension, None, &now);
    let binding = json!({ "name": BINDING });
    cdp::send_to(&mut browser, session, "Runtime.enable", json!({}));
    cdp::send_to(&mut browser, session, "Runtime.addBinding", binding);
    evaluate(&mut browser, session, &script);
    let ear = Ear::Worker(session.to_string());
    s.extensions.hub.told.insert(ear, now);
}

/// The script for a worker or (with its number) a popup.
pub fn shim(extension: &Extension, popup: Option<Option<i64>>, now: &Value) -> String {
    let init = json!({
        "k": "init",
        "options": extension.options,
        "popup": popup.is_some(),
        "self": popup.flatten(),
        "now": now,
    });
    format!("{SHIM}({init});")
}

fn evaluate(browser: &mut Browser, session: &str, script: &str) {
    let params = json!({ "expression": script, "silent": true });
    cdp::send_to(browser, session, "Runtime.evaluate", params);
}

fn tell(s: &State, ear: &Ear, message: &Value) {
    let script = format!("{HEAR}({message})");
    match ear {
        Ear::Worker(session) => {
            if let Some(mut browser) = host_browser(s) {
                evaluate(&mut browser, session, &script);
            }
        }
        Ear::Popup(id) => {
            if let Some(mut browser) = extensions::popup_browser(s, *id) {
                let params = json!({ "expression": script, "silent": true });
                cdp::send(&mut browser, "Runtime.evaluate", params);
            }
        }
    }
}

fn worker_of(extension: &str) -> Option<String> {
    WORKERS.with(|w| {
        let workers = w.borrow();
        let found = workers.iter().find(|(_, w)| w.extension == extension);
        found.map(|(session, _)| session.clone())
    })
}

/// Give an extension's worker something the user did, and start the worker if
/// it has stopped. Whether it runs is not known for certain, so the message is
/// kept until the shim has said that it came, and sent again when it is ready.
fn deliver(s: &mut State, extension: &str, mut message: Value) {
    tell_tabs(s);
    if let Some(mut browser) = host_browser(s) {
        // Nothing happens if it runs.
        let scope = json!({ "scopeURL": page_url(extension, "") });
        cdp::send(&mut browser, "ServiceWorker.startWorker", scope);
    }
    let hub = &mut s.extensions.hub;
    hub.sent += 1;
    let n = hub.sent;
    message["n"] = json!(n);
    let list = hub.waiting.entry(extension.into()).or_default();
    list.push((n, message.clone()));
    if let Some(session) = worker_of(extension) {
        tell(s, &Ear::Worker(session), &message);
    }
    let id = extension.to_string();
    engine::post_local_delayed(WAKE_MS, move || {
        later(move |s| {
            if came(s, &id, n) {
                tracing::warn!("an extension's worker did not start");
            }
        })
    });
}

/// Forget a message that has arrived. False if it was forgotten already.
fn came(s: &mut State, extension: &str, n: u64) -> bool {
    let waiting = &mut s.extensions.hub.waiting;
    let Some(list) = waiting.get_mut(extension) else {
        return false;
    };
    let before = list.len();
    list.retain(|(m, _)| *m != n);
    let found = list.len() < before;
    if list.is_empty() {
        waiting.remove(extension);
    }
    found
}

// ------------------------------------------------------- the tabs ---------

fn tabs_for(s: &State, extension: &str) -> Value {
    let hub = &s.extensions.hub;
    let mut wins = Vec::new();
    let mut list = Vec::new();
    let mut open = serde_json::Map::new();
    let granted = hub.grants.get(extension);
    for (id, w) in &s.windows {
        if !extensions::serves(s, *id) {
            continue;
        }
        wins.push(*id);
        // Those of the other workspaces come after the ones shown. Nothing is
        // said of a workspace with its own logins.
        let parked = w.parked.iter().map(|(of, p)| (of, &p.tabs));
        let strips = std::iter::once((&w.workspace, &w.tabs)).chain(parked);
        let tabs = strips
            .filter(|(of, _)| !workspaces::own_logins(s, **of))
            .flat_map(|(_, tabs)| tabs);
        for (index, tab) in tabs.enumerate() {
            let (Some(t), Some(number)) = (s.tabs.get(tab), tab_number(s, *tab)) else {
                continue;
            };
            list.push(json!({
                "id": number,
                "win": id,
                "index": index,
                "active": w.active == Some(*tab),
                "pinned": t.pinned,
                "loading": t.loading,
                "own": scheme::is_internal(&t.url) || t.url.is_empty() || t.reader.is_some(),
                // Says that the address or title is another, not which.
                "mark": format!("{:x}", hub.salt.hash_one((&t.url, &t.title, &t.favicon))),
            }));
            if granted
                .and_then(|g| g.get(tab))
                .is_some_and(|site| Some(site) == site_of(&t.url).as_ref() && t.reader.is_none())
            {
                open.insert(
                    number.to_string(),
                    json!({ "url": t.url, "title": t.title }),
                );
            }
        }
    }
    let focus = s.last_window_focus.filter(|w| wins.contains(w));
    json!({
        "focus": focus.or(wins.first().copied()),
        "wins": wins,
        "tabs": list,
        "open": open,
        "popup": extensions::popup_number(s, extension),
        "shown": is_shown(s, extension),
    })
}

/// Tell every listener what has changed among the tabs.
pub fn tell_tabs(s: &mut State) {
    let mut ears: Vec<(Ear, String)> = WORKERS.with(|w| {
        let workers = w.borrow();
        let list = workers.iter();
        list.map(|(session, w)| (Ear::Worker(session.clone()), w.extension.clone()))
            .collect()
    });
    ears.extend(extensions::open_popup_of(s).map(|(id, e)| (Ear::Popup(id), e)));
    for (ear, extension) in ears {
        let now = tabs_for(s, &extension);
        // One that has not got the shim yet gets this with it.
        let Some(told) = s.extensions.hub.told.get_mut(&ear) else {
            continue;
        };
        if *told != now {
            *told = now.clone();
            tell(s, &ear, &json!({ "k": "sync", "now": now }));
        }
    }
}

/// The popup has been given the shim with these tabs.
pub fn popup_told(s: &mut State, browser_id: i32, now: Value) {
    s.extensions.hub.told.insert(Ear::Popup(browser_id), now);
}

pub fn popup_tabs(s: &State, extension: &str) -> Value {
    tabs_for(s, extension)
}

pub fn popup_gone(s: &mut State, browser_id: i32) {
    s.extensions.hub.told.remove(&Ear::Popup(browser_id));
}

/// A page has been loaded in the tab: what was set for the last one is over.
pub fn page_changed(s: &mut State, tab: TabId) {
    let Some(number) = tab_number(s, tab) else {
        return;
    };
    let mut changed = false;
    for button in s.extensions.hub.buttons.values_mut() {
        changed |= button.forget_tab(number);
    }
    if changed {
        draw_soon(s);
    }
}

// -------------------------------------------------------- activeTab -------

fn site_of(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    ["http", "https"]
        .contains(&url.scheme())
        .then(|| url.origin().ascii_serialization())
}

/// The user has chosen the extension with this tab in front: it may see and
/// use the page, until the tab shows another site.
pub fn grant(s: &mut State, extension: &str, tab: Option<TabId>) {
    if !extensions::find(s, extension).is_some_and(|e| e.active_tab) {
        return;
    }
    let Some(t) = tab.and_then(|t| s.tabs.get(&t)) else {
        return;
    };
    if t.ai != ferrite_mcp::policy::Control::None || t.reader.is_some() {
        return;
    }
    if let Some(site) = site_of(&t.url) {
        let id = t.id;
        let grants = s.extensions.hub.grants.entry(extension.into()).or_default();
        grants.insert(id, site);
        grants.retain(|t, _| s.tabs.contains_key(t));
    }
}

fn may_use(s: &State, extension: &str, tab: TabId) -> bool {
    let site = s
        .extensions
        .hub
        .grants
        .get(extension)
        .and_then(|g| g.get(&tab));
    let t = s.tabs.get(&tab);
    site.is_some()
        && t.is_some_and(|t| {
            t.ai == ferrite_mcp::policy::Control::None
                && t.reader.is_none()
                && site_of(&t.url).as_ref() == site
        })
}

/// Run an extension's code in the page of a tab where it was chosen.
fn inject(s: &mut State, ear: Ear, extension: &str, said: &Value) -> Result<(), &'static str> {
    const NO: &str = "Cannot access contents of the page.";
    let tab = said["tab"]
        .as_i64()
        .and_then(|n| numbered(s, n))
        .ok_or(NO)?;
    let known = extensions::find(s, extension).is_some_and(|e| e.scripting);
    if !known || !may_use(s, extension, tab) {
        return Err(NO);
    }
    let code = said["code"].as_str().ok_or("No code.")?.to_string();
    let code = match said["op"].as_str() {
        Some("run") => code,
        // Not a <style>, which the page's security policy could forbid.
        Some(op) => format!(
            "((css, on) => {{ const key = Symbol.for('ferrite.css'); \
             const all = globalThis[key] || (globalThis[key] = new Map()); \
             const list = document.adoptedStyleSheets; const old = all.get(css); \
             if (on && !old) {{ const sheet = new CSSStyleSheet(); sheet.replaceSync(css); \
             all.set(css, sheet); document.adoptedStyleSheets = [...list, sheet]; }} \
             if (!on && old) {{ all.delete(css); document.adoptedStyleSheets = list.filter(s => s !== old); }} \
             }})({}, {})",
            json!(code),
            op == "css"
        ),
        None => return Err("No code."),
    };
    let main = said["main"] == json!(true) && said["op"] == json!("run");
    let mut browser = s.tabs.get(&tab).and_then(|t| t.browser.clone()).ok_or(NO)?;
    let (q, id) = (said["q"].clone(), extension.to_string());
    let done = move |r: cdp::CdpResult| {
        later(move |s| {
            let failed = r
                .as_ref()
                .ok()
                .and_then(|v| v.pointer("/exceptionDetails/exception/description"));
            let message = match (&r, failed) {
                (_, Some(why)) => json!({ "k": "reply", "q": q, "error": why }),
                (Ok(v), None) => {
                    json!({ "k": "reply", "q": q, "value": v.pointer("/result/value") })
                }
                (Err(_), None) => json!({ "k": "reply", "q": q, "error": NO }),
            };
            tell(s, &ear, &message);
        });
    };
    let run = move |browser: &mut Browser,
                    context: Option<Value>,
                    done: Box<dyn FnOnce(cdp::CdpResult)>| {
        let mut params = json!({ "expression": code, "awaitPromise": true, "returnByValue": true, "userGesture": true });
        if let Some(context) = context {
            params["contextId"] = context;
        }
        let reply = Box::new(move |_: Option<&mut Browser>, r| done(r));
        cdp::request(browser, "Runtime.evaluate", params, 30_000, reply);
    };
    let world = json!({ "worldName": format!("extension-{id}") });
    let frame = Box::new(move |b: Option<&mut Browser>, r: cdp::CdpResult| {
        let frame = r.ok().and_then(|v| v.pointer("/frameTree/frame").cloned());
        let browser = b.cloned();
        // Asked again now that Chromium has said which page is there.
        later(move |s| {
            let url = frame
                .as_ref()
                .and_then(|f| f["url"].as_str())
                .and_then(site_of);
            let same = url.is_some() && url == s.tabs.get(&tab).and_then(|t| site_of(&t.url));
            let (Some(mut browser), Some(frame), true) =
                (browser, frame, same && may_use(s, &id, tab))
            else {
                return done(Err(NO.into()));
            };
            if main {
                return run(&mut browser, None, Box::new(done));
            }
            let mut world = world;
            world["frameId"] = frame["id"].clone();
            let reply = Box::new(move |b: Option<&mut Browser>, r: cdp::CdpResult| {
                match (b, r.ok().and_then(|v| v.get("executionContextId").cloned())) {
                    (Some(browser), Some(context)) => run(browser, Some(context), Box::new(done)),
                    _ => done(Err(NO.into())),
                }
            });
            cdp::request(&mut browser, "Page.createIsolatedWorld", world, 5000, reply);
        });
    });
    cdp::request(&mut browser, "Page.getFrameTree", json!({}), 5000, frame);
    Ok(())
}

// ---------------------------------------------- what an extension says ----

/// The shim in a worker or popup has called the binding. Not to be trusted.
fn heard(s: &mut State, ear: Ear, said: Value) {
    let extension = match &ear {
        Ear::Worker(session) => {
            WORKERS.with(|w| w.borrow().get(session).map(|w| w.extension.clone()))
        }
        Ear::Popup(id) => extensions::popup_extension(*id),
    };
    let Some(extension) = extension.filter(|e| extensions::find(s, e).is_some_and(|e| e.enabled))
    else {
        return;
    };
    let q = said["q"].clone();
    let answer = |s: &State, r: Result<Value, &str>| {
        let message = match r {
            Ok(value) => json!({ "k": "reply", "q": q, "value": value }),
            Err(why) => json!({ "k": "reply", "q": q, "error": why }),
        };
        tell(s, &ear, &message);
    };
    match said["k"].as_str() {
        Some("ready") => {
            tracing::debug!("{extension} has the shim");
            if matches!(ear, Ear::Worker(_)) {
                let waiting = s.extensions.hub.waiting.get(&extension);
                for (_, message) in waiting.into_iter().flatten() {
                    tell(s, &ear, message);
                }
            }
            let first = said["menus"] == json!(true)
                && matches!(ear, Ear::Worker(_))
                && s.extensions.hub.menus.complete(&extension);
            if first {
                save_menus(s);
                // It may have been installed before Ferrite listened, and
                // have made its menus unheard.
                engine::post_local_delayed(3000, move || {
                    later(move |s| {
                        let menu = s.extensions.hub.menus.of(&extension);
                        if menu.is_some_and(|m| m.is_empty()) {
                            tell(s, &ear, &json!({ "k": "again" }));
                        }
                    })
                });
            }
        }
        Some("got") => {
            if let (Ear::Worker(_), Some(n)) = (&ear, said["n"].as_u64()) {
                came(s, &extension, n);
            }
        }
        Some("open") => open(s, ear, &extension, &said),
        Some("tab") => {
            let Some(tab) = said["id"].as_i64().and_then(|n| numbered(s, n)) else {
                return answer(s, Err("No tab with that id."));
            };
            if let Some(pinned) = said["pinned"].as_bool() {
                tabs::set_pinned(s, tab, pinned);
            }
            let win = s.tabs.get(&tab).map(|t| t.win);
            if let (Some(win), Some(true)) = (win, said["active"].as_bool()) {
                tabs::activate(s, win, tab);
            }
            tell_tabs(s);
            answer(s, Ok(Value::Null));
        }
        Some("close") => {
            let ids = said["ids"].as_array().cloned().unwrap_or_default();
            for number in ids.iter().filter_map(Value::as_i64).take(1000) {
                if let Some(tab) = numbered(s, number) {
                    tabs::close_tab(s, tab);
                }
            }
            answer(s, Ok(Value::Null));
        }
        Some("popup") => {
            let win = focused(s);
            let shown = win
                .is_some_and(|w| extensions::popup_page(s, &extension, s.active_tab(w)).is_some());
            match (win, shown) {
                (Some(win), true) => {
                    let (x, y) = extensions::default_corner(s, win);
                    extensions::open_popup(s, win, &extension, x, y);
                    answer(s, Ok(Value::Null));
                }
                _ => answer(s, Err("No popup to open.")),
            }
        }
        Some("button") => {
            let mut set = said["set"].clone();
            // Only a page of its own; anything else counts as none.
            let page = set["popup"].as_str().unwrap_or("");
            if !page.is_empty() && !is_page_of(page, &extension) {
                set["popup"] = json!("");
            }
            let tab = said["tab"].as_i64();
            if tab.is_none() || tab.and_then(|t| numbered(s, t)).is_some() {
                let button = s.extensions.hub.buttons.entry(extension).or_default();
                if button.apply(tab, &set) {
                    draw_soon(s);
                }
            }
        }
        Some("menu") => {
            tracing::debug!("{extension}: menu {}", said["op"]);
            let Some(menu) = s.extensions.hub.menus.of_mut(&extension) else {
                return;
            };
            let changed = match said["op"].as_str() {
                Some("create")
                    if said["known"] == json!(true) && menu.has(&said["props"]["id"]) =>
                {
                    false
                }
                Some("create") => menu.create(&said["props"]),
                Some("update") => menu.update(&said["id"], &said["props"]),
                Some("remove") => menu.remove(&said["id"]),
                Some("removeAll") => {
                    menu.clear();
                    true
                }
                _ => false,
            };
            if changed {
                save_menus(s);
            }
        }
        Some("inject") => {
            if let Err(why) = inject(s, ear.clone(), &extension, &said) {
                answer(s, Err(why));
            }
        }
        _ => {}
    }
}

fn focused(s: &State) -> Option<WinId> {
    let has = |w: &WinId| extensions::serves(s, *w);
    s.last_window_focus
        .filter(has)
        .or_else(|| s.windows.keys().copied().find(has))
}

/// The extension wants to show a page: it gets a tab, and that tab's number.
fn open(s: &mut State, ear: Ear, extension: &str, said: &Value) {
    let q = said["q"].clone();
    let url = said["url"].as_str().unwrap_or("");
    let wanted = said["win"].as_u64().and_then(|w| u32::try_from(w).ok());
    let win = wanted
        .filter(|w| extensions::serves(s, *w))
        .or_else(|| focused(s));
    let allowed = url.is_empty() || may_open(url, extension);
    if !allowed {
        tracing::warn!("an extension may not open {url:.100}");
    }
    let (Some(win), true) = (win, allowed) else {
        let why = json!({ "k": "reply", "q": q, "error": "The page cannot be opened." });
        return tell(s, &ear, &why);
    };
    let active = said["active"] != json!(false);
    let place = extensions::place(s, win);
    let opts = tabs::NewTab {
        opener: s.active_tab(win).filter(|_| place.is_none()),
        background: !active,
        workspace: place,
        ..Default::default()
    };
    if active && matches!(ear, Ear::Worker(_)) {
        extensions::close_popup(s);
    }
    let Some(tab) = tabs::new_tab(s, win, url, opts) else {
        return;
    };
    if said["pinned"] == json!(true) {
        tabs::set_pinned(s, tab, true);
    }
    opened(tab, ear, q, active, 40);
}

/// Answer once the tab has its browser, and so its number.
fn opened(tab: TabId, ear: Ear, q: Value, active: bool, tries: u32) {
    engine::post_local_delayed(50, move || {
        later(move |s| {
            let number = tab_number(s, tab);
            if number.is_none() && tries > 0 {
                return opened(tab, ear, q, active, tries - 1);
            }
            tell_tabs(s);
            tell(s, &ear, &json!({ "k": "reply", "q": q, "value": number }));
            if active && matches!(ear, Ear::Popup(_)) {
                extensions::close_popup(s);
            }
        })
    });
}

fn save_menus(s: &mut State) {
    if std::mem::replace(&mut s.extensions.hub.save_scheduled, true) {
        return;
    }
    engine::post_local_delayed(1000, || {
        later(|s| {
            s.extensions.hub.save_scheduled = false;
            if let Err(e) = s.extensions.hub.menus.save(&s.paths.extension_menus) {
                tracing::warn!("could not save the extensions' menus: {e:#}");
            }
        })
    });
}

// ----------------------------------------------------- the toolbar --------

pub fn is_shown(s: &State, extension: &str) -> bool {
    !s.settings
        .extensions_unpinned
        .iter()
        .any(|e| e == extension)
}

/// Show or hide the button in the toolbar.
pub fn show_button(s: &mut State, extension: &str, show: bool) {
    let list = &mut s.settings.extensions_unpinned;
    list.retain(|e| e != extension);
    if !show {
        list.push(extension.to_string());
    }
    s.save_settings();
    s.mark_all_dirty();
}

fn draw_soon(s: &mut State) {
    if std::mem::replace(&mut s.extensions.hub.draw_scheduled, true) {
        return;
    }
    engine::post_local_delayed(80, || {
        later(|s| {
            s.extensions.hub.draw_scheduled = false;
            let wins: Vec<WinId> = s.windows.keys().copied().collect();
            for win in wins {
                draw(s, win);
            }
        })
    });
}

/// The toolbar page has been loaded: it knows nothing.
pub fn toolbar_loaded(s: &mut State, win: WinId) {
    s.extensions.hub.drawn.remove(&win);
}

/// Show the buttons as they are for the window's front tab.
pub fn draw(s: &mut State, win: WinId) {
    if !extensions::has_extensions(s, win) {
        // The page takes the buttons away by itself.
        s.extensions.hub.drawn.remove(&win);
        return;
    }
    if !s.windows.get(&win).is_some_and(|w| w.ui_ready) {
        return;
    }
    let tab = s.active_tab(win).and_then(|t| tab_number(s, t));
    let shown = s
        .extensions
        .list
        .iter()
        .filter(|e| e.enabled && is_shown(s, &e.id));
    let list: Vec<Value> = shown
        .map(|e| {
            let look = s.extensions.hub.buttons.get(&e.id).map(|b| b.look(tab)).unwrap_or_default();
            // "<<…>>" stands for a count that only Chromium's toolbar knows.
            let badge = look.badge.filter(|b| !b.starts_with("<<"));
            json!({
                "id": e.id,
                "title": look.title.filter(|t| !t.is_empty()).or(e.title.clone()).unwrap_or(e.name.clone()),
                "name": e.name,
                "icon": look.icon.or(e.icon.clone()),
                "badge": badge,
                "color": look.color,
                "off": look.enabled == Some(false),
            })
        })
        .collect();
    let list = Value::Array(list);
    if s.extensions.hub.drawn.get(&win) != Some(&list) {
        s.ui_call(win, "onExtensions", &list);
        s.extensions.hub.drawn.insert(win, list);
    }
}

pub fn window_gone(s: &mut State, win: WinId) {
    s.extensions.hub.drawn.remove(&win);
}

/// The button was pressed: the popup, or a click for the extension.
pub fn click(s: &mut State, win: WinId, extension: &str, x: i32, y: i32) {
    if !extensions::has_extensions(s, win)
        || !extensions::find(s, extension).is_some_and(|e| e.enabled)
    {
        return;
    }
    let tab = s.active_tab(win);
    let number = tab.and_then(|t| tab_number(s, t));
    let look = s
        .extensions
        .hub
        .buttons
        .get(extension)
        .map(|b| b.look(number));
    if look.is_some_and(|l| l.enabled == Some(false)) {
        return;
    }
    grant(s, extension, tab);
    if extensions::popup_page(s, extension, tab).is_some() {
        extensions::open_popup(s, win, extension, x, y);
    } else {
        s.last_window_focus = Some(win);
        deliver(s, extension, json!({ "k": "click" }));
    }
}

/// Is this key an extension's? Then it gets it.
pub fn key(browser_id: i32, key: i32, modifiers: u32) -> bool {
    use ferrite_core::commands::{ALT, COMMAND, CONTROL, SHIFT};
    let modifiers = modifiers & (ALT | COMMAND | CONTROL | SHIFT);
    let found = SHORTCUTS.with(|s| {
        let list = s.borrow();
        let fits = |s: &&Shortcut| s.key == key && s.modifiers == modifiers;
        list.iter().find(fits).cloned()
    });
    let Some(found) = found else { return false };
    let here = super::with_state(|s| {
        s.win_of_browser(browser_id)
            .is_some_and(|w| extensions::has_extensions(s, w))
            && extensions::find(s, &found.extension).is_some_and(|e| e.enabled)
    });
    if here != Some(true) {
        return false;
    }
    later(move |s| {
        let Some(win) = s.win_of_browser(browser_id) else {
            return;
        };
        if matches!(
            found.command.as_str(),
            "_execute_action" | "_execute_browser_action"
        ) {
            let (x, y) = extensions::default_corner(s, win);
            return click(s, win, &found.extension, x, y);
        }
        s.last_window_focus = Some(win);
        grant(s, &found.extension, s.active_tab(win));
        let message = json!({ "k": "command", "name": found.command });
        deliver(s, &found.extension, message);
    });
    true
}

// ------------------------------------------------ entries in menus --------

/// One extension's part of a menu.
pub struct Section {
    pub extension: String,
    pub name: String,
    pub items: Vec<Shown>,
}

/// The entries for a click in the page of this browser.
pub fn sections(s: &State, browser_id: i32, click: &Click) -> Vec<Section> {
    let has = s
        .win_of_browser(browser_id)
        .is_some_and(|w| extensions::has_extensions(s, w));
    let tab = s.tab_of_browser(browser_id).and_then(|t| s.tabs.get(&t));
    if !has || !tab.is_some_and(|t| !scheme::is_internal(&t.url) && t.reader.is_none()) {
        return Vec::new();
    }
    let list = s.extensions.list.iter().filter(|e| e.enabled);
    list.filter_map(|e| {
        let items = s.extensions.hub.menus.of(&e.id)?.for_click(click);
        (!items.is_empty()).then(|| Section {
            extension: e.id.clone(),
            name: e.name.clone(),
            items,
        })
    })
    .collect()
}

/// Add entries to a menu. Their numbers start at `first`; what they stand for
/// is added to `choices` in the same order.
pub fn add_items(
    model: &mut MenuModel,
    section: &Section,
    first: i32,
    choices: &mut Vec<(String, Value)>,
) {
    fn add(
        model: &mut MenuModel,
        items: &[Shown],
        extension: &str,
        first: i32,
        choices: &mut Vec<(String, Value)>,
    ) {
        for item in items {
            let id = first + choices.len() as i32;
            choices.push((extension.to_string(), item.id.clone()));
            let label = engine::cef_str(&item.title);
            if !item.children.is_empty() {
                if let Some(mut sub) = model.add_sub_menu(id, Some(&label)) {
                    add(&mut sub, &item.children, extension, first, choices);
                }
            } else {
                match item.kind {
                    Kind::Separator => {
                        model.add_separator();
                        continue;
                    }
                    Kind::Normal => model.add_item(id, Some(&label)),
                    Kind::Checkbox => model.add_check_item(id, Some(&label)),
                    Kind::Radio => model.add_radio_item(id, Some(&label), extension.len() as i32),
                };
                if item.checked {
                    model.set_checked(id, 1);
                }
            }
            if !item.enabled {
                model.set_enabled(id, 0);
            }
        }
    }
    add(model, &section.items, &section.extension, first, choices);
}

/// The user chose an entry, in a page (`click`) or on the button.
pub fn chosen(
    s: &mut State,
    tab: Option<TabId>,
    extension: &str,
    item: Value,
    click: Option<Click>,
) {
    let Some(menu) = s.extensions.hub.menus.of_mut(extension) else {
        return;
    };
    let mut info = json!({ "menuItemId": item, "editable": false });
    if let Some(parent) = menu.parent(&item) {
        info["parentMenuItemId"] = parent.clone();
    }
    if let Some((was, is)) = menu.choose(&item) {
        info["wasChecked"] = json!(was);
        info["checked"] = json!(is);
        save_menus(s);
    }
    let page = tab.and_then(|t| s.tabs.get(&t)).map(|t| t.url.clone());
    if let Some(page) = page.filter(|p| !scheme::is_internal(p)) {
        info["pageUrl"] = json!(page);
    }
    if let Some(click) = click {
        info["editable"] = json!(click.editable);
        let parts = [
            ("frameUrl", click.frame),
            ("linkUrl", click.link),
            ("srcUrl", click.source),
            ("mediaType", click.media.map(str::to_string)),
            (
                "selectionText",
                Some(click.selection).filter(|t| !t.is_empty()),
            ),
        ];
        for (name, value) in parts {
            if let Some(value) = value {
                info[name] = json!(value);
            }
        }
    }
    grant(s, extension, tab);
    if let Some(win) = tab.and_then(|t| s.tabs.get(&t)).map(|t| t.win) {
        s.last_window_focus = Some(win);
    }
    let number = tab.and_then(|t| tab_number(s, t));
    let message = json!({ "k": "chosen", "tab": number, "info": info });
    deliver(s, extension, message);
}

/// The menu of an extension's button.
pub fn button_section(s: &State, extension: &str) -> Option<Section> {
    let e = extensions::find(s, extension)?;
    Some(Section {
        extension: e.id.clone(),
        name: e.name.clone(),
        items: s.extensions.hub.menus.of(extension)?.for_button(),
    })
}

/// Open the extension's settings page.
pub fn options(s: &mut State, win: WinId, extension: &str) {
    let page = extensions::find(s, extension).and_then(|e| e.options.clone());
    if let Some(page) = page {
        let url = page_url(extension, &page);
        if is_page_of(&url, extension) && extensions::has_extensions(s, win) {
            tabs::new_tab(s, win, &url, tabs::NewTab::foreground());
            window::raise(s, win);
        }
    }
}
