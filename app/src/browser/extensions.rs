//! Chrome extensions (standard edition, normal windows).
//!
//! Chromium does the real work: extensions are installed from the Chrome Web
//! Store in an ordinary tab, with Chromium's own question about permissions,
//! and run in the profile's tabs (not in private or AI windows, which have
//! contexts of their own). Ferrite adds what Chromium's window would have:
//!
//! - **The list** for the toolbar button, read from the preference
//!   `extensions.settings` ([`refresh`]).
//! - **The popup** of an extension, a browser of its own above the page
//!   ([`open_popup`]). Alloy tabs are in no Chrome window, so Chromium answers
//!   "no tab" when an extension asks for the active one. `extension_shim.js`
//!   answers instead, in the popup and, while it is open, in the extension's
//!   background worker. It gets there over DevTools: the popup's browser first
//!   shows the extension's manifest, attaches to the worker, and then loads
//!   the real page. CEF does not say which id Chromium gives a tab, so that
//!   manifest page is also used to find it ([`find_tab`]).
//! - **The window "Extensions"** ([`open_manager`]): Chromium's own
//!   `chrome://extensions`, where they are turned off and removed. It needs a
//!   Chrome-style view, so it is a window of its own, and can show nothing else.
//!
//! An extension's page is not trusted: it can open web pages and its own pages
//! in tabs ([`may_open`]), and reaches neither `ferrite://` nor the JSON API.

use super::{cdp, later, next_id, scheme, tabs, window, BrowserRef, State, TabId, WinId};
use crate::engine::{self, cef_str, from_userfree};
use cef::*;
use ferrite_core::extensions::{installed, is_page_of, may_open, page_url, Extension};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

pub const MANAGER_URL: &str = "chrome://extensions/";
pub const STORE_URL: &str = "https://chromewebstore.google.com/category/extensions";

const SHIM: &str = include_str!("extension_shim.js");
/// What the shim calls to open a tab.
const BINDING: &str = "__ferriteOpen";
const SHIM_OFF: &str = "{const s=globalThis[Symbol.for('ferrite.extension')];if(s)s.on=false}";

// Chromium's limits for a popup.
const MIN_SIZE: Size = Size {
    width: 25,
    height: 25,
};
const MAX_SIZE: Size = Size {
    width: 800,
    height: 600,
};
/// The tabs created before this page: their ids, and which of them are muted.
/// Every extension may see that much. Ids are handed out one after another.
const TABS_BEFORE: &str = "(async () => {
  const me = (await chrome.tabs.getCurrent()).id, all = [], muted = [];
  await Promise.all(Array.from({ length: 3000 }, (_, i) => chrome.tabs.get(me - 1 - i).then(t => {
    all.push(t.id);
    if (t.mutedInfo && t.mutedInfo.muted) muted.push(t.id);
  }, () => {})));
  return { me, all, muted };
})()";
const OWN_ID: &str = "chrome.tabs.getCurrent().then(t => ({ me: t.id }))";
const MUTED_OF: &str = "(async ids => {
  const muted = [];
  await Promise.all(ids.map(i => chrome.tabs.get(i).then(t => {
    if (t.mutedInfo && t.mutedInfo.muted) muted.push(i);
  }, () => {})));
  return muted;
})";
/// Largest DevTools message looked at.
const MAX_MESSAGE: usize = 256 * 1024;

/// What [`State`] keeps about extensions.
#[derive(Default)]
pub struct Extensions {
    pub list: Vec<Extension>,
    observer: Option<Registration>,
    popup: Option<Popup>,
    /// Popups on their way out, until their browser has closed.
    closing: Vec<Popup>,
    manager: Option<Window>,
}

struct Popup {
    serial: u32,
    win: WinId,
    /// The tab it is about, unless that is one of Ferrite's own pages.
    tab: Option<TabId>,
    browser: Option<Browser>,
    overlay: OverlayController,
    /// Where it hangs: the right end and the top, in the window.
    corner: (i32, i32),
    shown: bool,
}

/// A popup's DevTools side. Callbacks of the observer may not touch the state.
struct Link {
    extension: String,
    popup_url: String,
    options: Option<String>,
    /// The id that the popup itself has as a "tab".
    own_id: Option<i64>,
    /// The shim with its arguments, once the tab's id is known.
    script: String,
    started: bool,
    /// The background worker, if it runs.
    workers: Vec<String>,
}

thread_local! {
    static LINKS: RefCell<HashMap<i32, Link>> = RefCell::new(HashMap::new());
    static REFRESHING: Cell<bool> = const { Cell::new(false) };
}

/// Whether a window of this kind has extensions.
pub fn offered(private: bool, ai: bool) -> bool {
    !ferrite_mcp::edition::MCP_EDITION && !private && !ai
}

/// Whether the window offers them now: not while it shows a workspace with
/// its own logins, where they do not run.
pub fn shown(s: &State, win: WinId) -> bool {
    s.windows.get(&win).is_some_and(|w| {
        offered(w.private, w.ai.is_some()) && !super::workspaces::own_logins(s, w.workspace)
    })
}

fn has_extensions(s: &State, win: WinId) -> bool {
    shown(s, win) && s.windows.get(&win).is_some_and(|w| !w.closing)
}

// ------------------------------------------------------------- the list ----

pub fn start(s: &mut State) {
    if ferrite_mcp::edition::MCP_EDITION {
        return;
    }
    refresh(s);
    let Some(context) = request_context_get_global_context() else {
        return;
    };
    let mut observer = Changed::new();
    s.extensions.observer =
        context.add_preference_observer(Some(&cef_str("extensions.settings")), Some(&mut observer));
}

wrap_preference_observer! {
    struct Changed;

    impl PreferenceObserver {
        fn on_preference_changed(&self, _name: Option<&CefString>) {
            // It changes often, for things that do not matter here.
            if !REFRESHING.with(|r| r.replace(true)) {
                engine::post_local_delayed(300, || {
                    REFRESHING.with(|r| r.set(false));
                    later(refresh);
                });
            }
        }
    }
}

fn refresh(s: &mut State) {
    let list = read_list(s).unwrap_or_default();
    if list == s.extensions.list {
        return;
    }
    s.extensions.list = list;
    let open = s.extensions.popup.as_ref().and_then(|p| p.browser.as_ref());
    let gone = open.is_some_and(|b| {
        let id = LINKS.with(|l| l.borrow().get(&b.identifier()).map(|l| l.extension.clone()));
        !s.extensions
            .list
            .iter()
            .any(|e| e.enabled && Some(&e.id) == id.as_ref())
    });
    if gone {
        close_popup(s);
    }
    s.mark_all_dirty();
}

fn read_list(s: &State) -> Option<Vec<Extension>> {
    let context = request_context_get_global_context()?;
    let mut value = context.preference(Some(&cef_str("extensions.settings")))?;
    let text = from_userfree(&write_json(Some(&mut value), JsonWriterOptions::default()));
    let settings: Value = serde_json::from_str(&text).ok()?;
    Some(installed(
        &settings,
        &s.paths.cef_cache.join("Default/Extensions"),
    ))
}

// ------------------------------------------------------------ the popup ----

/// Open the popup of an extension with its right upper corner at (x, y) of the
/// window's toolbar.
pub fn open_popup(s: &mut State, win: WinId, id: &str, x: i32, y: i32) {
    close_popup(s);
    if !has_extensions(s, win) {
        return;
    }
    let found = s.extensions.list.iter().find(|e| e.id == id && e.enabled);
    let Some((extension, page)) = found.and_then(|e| Some((e.clone(), e.popup.clone()?))) else {
        return;
    };
    let popup_url = page_url(&extension.id, &page);
    if !is_page_of(&popup_url, &extension.id) {
        return;
    }
    let tab = s
        .active_tab(win)
        .filter(|t| s.tabs.get(t).is_some_and(|t| !scheme::is_internal(&t.url)));
    let link = Link {
        own_id: None,
        script: String::new(),
        options: extension.options.clone(),
        extension: extension.id.clone(),
        popup_url,
        started: false,
        workers: Vec::new(),
    };

    let Some(w) = s.windows.get(&win) else { return };
    let Some(native) = w.window.clone() else {
        return;
    };
    let mut corner = Point { x, y };
    w.ui_view.convert_point_to_window(Some(&mut corner));
    let serial = next_id();
    let mut client = s.extension_client.clone();
    let mut delegate = PopupDelegate::new(serial, std::rc::Rc::new(RefCell::new(Some(link))));
    let Some(view) = browser_view_create(
        Some(&mut client),
        Some(&cef_str(&page_url(&extension.id, "manifest.json"))),
        Some(&window::browser_settings(s)),
        None,
        None,
        Some(&mut delegate),
    ) else {
        tracing::error!("could not create the popup of an extension");
        return;
    };
    // Hidden until the page is there and has a size.
    let overlay = native.add_overlay_view(Some(&mut View::from(&view)), DockingMode::CUSTOM, 1);
    let Some(overlay) = overlay else {
        tracing::error!("could not show the popup of an extension");
        return;
    };
    s.extensions.popup = Some(Popup {
        serial,
        win,
        tab,
        browser: None,
        overlay,
        corner: (corner.x, corner.y),
        shown: false,
    });
}

wrap_browser_view_delegate! {
    struct PopupDelegate {
        serial: u32,
        link: std::rc::Rc<RefCell<Option<Link>>>,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 320, height: 200 }
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let Some(browser) = browser.cloned() else { return };
            let link = self.link.try_borrow_mut().ok().and_then(|mut l| l.take());
            if let Some(link) = link {
                LINKS.with(|l| l.borrow_mut().insert(browser.identifier(), link));
            }
            let serial = self.serial;
            later(move |s| created(s, serial, browser));
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

fn created(s: &mut State, serial: u32, browser: Browser) {
    match s.extensions.popup.as_mut().filter(|p| p.serial == serial) {
        Some(popup) => {
            s.browsers
                .insert(browser.identifier(), BrowserRef::Extension(popup.win));
            popup.browser = Some(browser);
        }
        None => {
            // Closed before it was there.
            if let Some(p) = s.extensions.closing.iter_mut().find(|p| p.serial == serial) {
                p.browser = Some(browser.clone());
            }
            if let Some(host) = browser.host() {
                host.close_browser(1);
            }
        }
    }
}

/// The popup that this browser is, if it is the open one.
fn open_one(s: &mut State, browser_id: i32) -> Option<&mut Popup> {
    s.extensions.popup.as_mut().filter(|p| {
        p.browser
            .as_ref()
            .is_some_and(|b| b.identifier() == browser_id)
    })
}

/// A page has loaded in a popup's browser: first the manifest, then the popup.
pub fn loaded(s: &mut State, browser_id: i32) {
    let Some(popup) = open_one(s, browser_id) else {
        return;
    };
    let (tab, Some(browser)) = (popup.tab, popup.browser.clone()) else {
        return;
    };
    let first = LINKS.with(|l| {
        l.borrow_mut()
            .get_mut(&browser_id)
            .is_some_and(|l| !std::mem::replace(&mut l.started, true))
    });
    if !first {
        // The popup itself. Only now: the size of the manifest says nothing.
        if let Some(host) = browser.host() {
            host.set_auto_resize_enabled(1, Some(&MIN_SIZE), Some(&MAX_SIZE));
        }
        return;
    }
    match tab {
        Some(tab) if s.tabs.get(&tab).is_some_and(|t| t.chrome_id.is_none()) => {
            find_tab(s, browser_id, tab)
        }
        _ => ask(s, browser_id, OWN_ID.into(), move |s, answer| {
            keep_own_id(browser_id, answer.as_ref());
            prepare(s, browser_id);
        }),
    }
}

fn keep_own_id(browser_id: i32, answer: Option<&Value>) {
    LINKS.with(|l| {
        if let Some(link) = l.borrow_mut().get_mut(&browser_id) {
            link.own_id = answer.and_then(|a| a.get("me")?.as_i64());
        }
    });
}

/// Run a script in the page with the manifest and go on with its answer.
fn ask(
    s: &mut State,
    browser_id: i32,
    script: String,
    then: impl FnOnce(&mut State, Option<Value>) + 'static,
) {
    let Some(mut browser) = open_one(s, browser_id).and_then(|p| p.browser.clone()) else {
        return;
    };
    let params = json!({ "expression": script, "awaitPromise": true, "returnByValue": true });
    let reply = |_: Option<&mut Browser>, answer: cdp::CdpResult| {
        let value = answer
            .ok()
            .and_then(|v| v.pointer("/result/value").cloned());
        later(move |s| then(s, value));
    };
    if cdp::request(
        &mut browser,
        "Runtime.evaluate",
        params,
        2000,
        Box::new(reply),
    )
    .is_none()
    {
        tracing::warn!("could not ask an extension's page");
    }
}

/// Find the tab's id by a sign that Ferrite can give and every extension can
/// see: the one that becomes muted for a moment. (An address would not do:
/// two tabs can show the same, and not every extension may see it.)
fn find_tab(s: &mut State, browser_id: i32, tab: TabId) {
    ask(s, browser_id, TABS_BEFORE.into(), move |s, before| {
        let ids = |v: Option<&Value>| -> Vec<i64> {
            let list = v.and_then(Value::as_array);
            list.into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect()
        };
        keep_own_id(browser_id, before.as_ref());
        let muted = ids(before.as_ref().and_then(|b| b.get("muted")));
        let mut open = ids(before.as_ref().and_then(|b| b.get("all")));
        open.retain(|id| !muted.contains(id));
        let host = s.tabs.get(&tab).and_then(|t| t.host());
        let Some(host) = host.filter(|h| h.is_audio_muted() == 0) else {
            return prepare(s, browser_id);
        };
        host.set_audio_muted(1);
        // Also if the popup is gone before the answer.
        let unmute = move || host.set_audio_muted(0);
        engine::post_local_delayed(300, unmute.clone());
        let script = format!("{MUTED_OF}({})", json!(open));
        ask(s, browser_id, script, move |s, now| {
            unmute();
            if let ([id], Some(t)) = (ids(now.as_ref()).as_slice(), s.tabs.get_mut(&tab)) {
                t.chrome_id = Some(*id);
            } else {
                tracing::warn!("could not tell the extension which tab is active");
            }
            prepare(s, browser_id);
        });
    });
}

/// Set the shim up in the popup's browser and the worker, then load the popup.
fn prepare(s: &mut State, browser_id: i32) {
    let Some(popup) = open_one(s, browser_id) else {
        return;
    };
    let (tab, Some(mut browser)) = (popup.tab, popup.browser.clone()) else {
        return;
    };
    let id = tab.and_then(|t| s.tabs.get(&t)).and_then(|t| t.chrome_id);
    let script = LINKS.with(|l| {
        let mut links = l.borrow_mut();
        let link = links.get_mut(&browser_id)?;
        link.script = format!(
            "{SHIM}({}, {}, {});",
            json!(id),
            json!(link.options),
            json!(link.own_id)
        );
        Some(link.script.clone())
    });
    let Some(script) = script else { return };
    cdp::send(&mut browser, "Runtime.enable", json!({}));
    cdp::send(
        &mut browser,
        "Runtime.addBinding",
        json!({ "name": BINDING }),
    );
    cdp::send(
        &mut browser,
        "Page.addScriptToEvaluateOnNewDocument",
        json!({ "source": script }),
    );
    // The popup is loaded also if there is no answer.
    let reply = move |_: Option<&mut Browser>, answer: cdp::CdpResult| {
        if let Err(e) = answer {
            tracing::warn!("could not reach the extension's worker: {e}");
        }
        later(move |s| go(s, browser_id));
    };
    let attach = json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true });
    let method = "Target.setAutoAttach";
    if cdp::request(&mut browser, method, attach, 2000, Box::new(reply)).is_none() {
        go(s, browser_id);
    }
}

fn go(s: &mut State, browser_id: i32) {
    let Some(browser) = open_one(s, browser_id).and_then(|p| p.browser.clone()) else {
        return;
    };
    let url = LINKS.with(|l| l.borrow().get(&browser_id).map(|l| l.popup_url.clone()));
    let (Some(frame), Some(url)) = (browser.main_frame(), url) else {
        return;
    };
    frame.load_url(Some(&cef_str(&url)));
}

/// The page wants this size. The manifest's size does not count.
pub fn resized(s: &mut State, browser_id: i32, size: Size) {
    tracing::debug!("popup wants {}x{}", size.width, size.height);
    let Some(popup) = open_one(s, browser_id) else {
        return;
    };
    let Some(browser) = popup.browser.clone() else {
        return;
    };
    let url = browser.main_frame().map(|f| from_userfree(&f.url()));
    let real = LINKS.with(|l| {
        l.borrow().get(&browser_id).is_some_and(|l| {
            url.is_some_and(|u| u.split(['?', '#']).next() == l.popup_url.split(['?', '#']).next())
        })
    });
    let win = popup.win;
    let (right, top) = popup.corner;
    let Some(native) = s.windows.get(&win).and_then(|w| w.window.clone()) else {
        return;
    };
    let room = native.bounds();
    let fit = |wanted: i32, min: i32, max: i32, room: i32| wanted.min(max).min(room).max(min);
    let width = fit(size.width, MIN_SIZE.width, MAX_SIZE.width, room.width - 8);
    let height = fit(
        size.height,
        MIN_SIZE.height,
        MAX_SIZE.height,
        room.height - top - 8,
    );
    let Some(popup) = open_one(s, browser_id) else {
        return;
    };
    popup.overlay.set_bounds(Some(&Rect {
        x: (right - width).max(4),
        y: top,
        width,
        height,
    }));
    if real && !popup.shown {
        popup.shown = true;
        popup.overlay.set_visible(1);
        if let Some(view) = popup.overlay.contents_view() {
            view.request_focus();
        }
    }
}

/// Another part of the browser got the keyboard: the popup is done.
pub fn focus_moved(s: &mut State, browser_id: i32) {
    let other = s.extensions.popup.as_ref().is_some_and(|p| {
        p.shown
            && p.browser
                .as_ref()
                .is_some_and(|b| b.identifier() != browser_id)
    });
    if other {
        close_popup(s);
    }
}

pub fn close_popup(s: &mut State) {
    let Some(popup) = s.extensions.popup.take() else {
        return;
    };
    popup.overlay.set_visible(0);
    let serial = popup.serial;
    if let Some(mut browser) = popup.browser.clone() {
        // The worker lives on: it must not go on hearing about this tab.
        let workers = LINKS.with(|l| {
            l.borrow()
                .get(&browser.identifier())
                .map(|l| l.workers.clone())
        });
        for worker in workers.unwrap_or_default() {
            evaluate(&mut browser, &worker, SHIM_OFF);
        }
    }
    s.extensions.closing.push(popup);
    // After the message above.
    engine::post_local_delayed(100, move || {
        later(move |s| {
            let popup = s.extensions.closing.iter().find(|p| p.serial == serial);
            if let Some(host) = popup.and_then(|p| p.browser.as_ref()?.host()) {
                host.close_browser(1);
            }
        })
    });
}

/// Its browser is closing (`do_close`): take the view away, which completes it.
pub fn detach(s: &mut State, browser_id: i32) {
    if open_one(s, browser_id).is_some() {
        // `window.close()` in the page.
        if let Some(popup) = s.extensions.popup.take() {
            s.extensions.closing.push(popup);
        }
    }
    s.extensions.closing.retain(|p| {
        let this = p
            .browser
            .as_ref()
            .is_some_and(|b| b.identifier() == browser_id);
        if this {
            p.overlay.destroy();
        }
        !this
    });
}

/// The browser is gone (UI thread, without the state).
pub fn closed(browser_id: i32) {
    LINKS.with(|l| l.borrow_mut().remove(&browser_id));
}

/// The window has moved or changed size, and the popup's place with it.
pub fn window_changed(s: &mut State, win: WinId) {
    if s.extensions
        .popup
        .as_ref()
        .is_some_and(|p| p.win == win && p.shown)
    {
        close_popup(s);
    }
}

/// A window has been destroyed, and what hung in it.
pub fn window_gone(s: &mut State, win: WinId) {
    if s.extensions.popup.as_ref().is_some_and(|p| p.win == win) {
        s.extensions.popup = None;
    }
    s.extensions.closing.retain(|p| p.win != win);
    if s.windows.is_empty() {
        if let Some(manager) = s.extensions.manager.clone() {
            engine::post_local(move || manager.close());
        }
    }
}

// ------------------------------------------------------ over DevTools ----

fn evaluate(browser: &mut Browser, session: &str, script: &str) {
    let params = json!({ "expression": script, "silent": true });
    cdp::send_to(browser, session, "Runtime.evaluate", params);
}

/// A raw DevTools message. True if it was for a popup's worker, which CEF's
/// own parser does not know about. Runs in CEF's observer callback.
pub fn on_message(browser: Option<&mut Browser>, message: &[u8]) -> bool {
    let Some(browser) = browser else { return false };
    let browser_id = browser.identifier();
    let ours = LINKS.with(|l| l.borrow().contains_key(&browser_id));
    if !ours || message.len() > MAX_MESSAGE {
        return false;
    }
    let Ok(message) = serde_json::from_slice::<Value>(message) else {
        return false;
    };
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
    let params = message.get("params").unwrap_or(&Value::Null);
    match message.get("method").and_then(Value::as_str) {
        Some("Target.attachedToTarget") => {
            let Some(session) = text(params, "sessionId") else {
                return true;
            };
            let target = params.get("targetInfo").unwrap_or(&Value::Null);
            let script = LINKS.with(|l| {
                let mut links = l.borrow_mut();
                let link = links.get_mut(&browser_id)?;
                let own = target.get("type").and_then(Value::as_str) == Some("service_worker")
                    && is_page_of(&text(target, "url")?, &link.extension);
                own.then(|| {
                    link.workers.push(session.clone());
                    link.script.clone()
                })
            });
            if let Some(script) = &script {
                let binding = json!({ "name": BINDING });
                cdp::send_to(browser, &session, "Runtime.enable", json!({}));
                cdp::send_to(browser, &session, "Runtime.addBinding", binding);
                evaluate(browser, &session, script);
            }
            let run = "Runtime.runIfWaitingForDebugger";
            cdp::send_to(browser, &session, run, json!({}));
            if let Some(script) = &script {
                // A worker that had not started may have had no `chrome` yet.
                evaluate(browser, &session, script);
            }
            true
        }
        Some("Target.detachedFromTarget") => {
            let session = text(params, "sessionId");
            LINKS.with(|l| {
                if let Some(link) = l.borrow_mut().get_mut(&browser_id) {
                    link.workers.retain(|w| Some(w) != session.as_ref());
                }
            });
            true
        }
        Some("Runtime.bindingCalled") => {
            if text(params, "name").as_deref() == Some(BINDING) {
                if let Some(url) = text(params, "payload") {
                    later(move |s| open_link(s, browser_id, &url));
                }
            }
            true
        }
        _ => message.get("sessionId").is_some(),
    }
}

/// The popup, or its worker, wants to show a page: it gets a tab.
pub fn open_link(s: &mut State, browser_id: i32, url: &str) {
    let extension = LINKS.with(|l| l.borrow().get(&browser_id).map(|l| l.extension.clone()));
    let Some(win) = open_one(s, browser_id).map(|p| p.win) else {
        return;
    };
    if !extension.is_some_and(|id| may_open(url, &id)) {
        tracing::warn!("an extension may not open {:.100}", url);
        return;
    }
    let opener = s.active_tab(win);
    let opts = tabs::NewTab {
        opener,
        ..Default::default()
    };
    close_popup(s);
    tabs::new_tab(s, win, url, opts);
}

/// May the main frame of a popup go to `target`? Otherwise it is a link.
pub fn popup_navigation(browser_id: i32, target: &str) -> bool {
    let own = LINKS.with(|l| {
        l.borrow()
            .get(&browser_id)
            .map(|l| is_page_of(target, &l.extension))
    });
    match own {
        // The first load may come before the link is known.
        None => target.starts_with("chrome-extension://"),
        Some(true) => true,
        Some(false) => {
            let target = target.to_string();
            later(move |s| open_link(s, browser_id, &target));
            false
        }
    }
}

// ------------------------------------------------ the window "Extensions" ----

pub fn open_manager(s: &mut State) {
    if ferrite_mcp::edition::MCP_EDITION {
        return;
    }
    close_popup(s);
    if let Some(manager) = &s.extensions.manager {
        manager.activate();
        manager.bring_to_top();
        return;
    }
    let mut client = s.manager_client.clone();
    let mut delegate = ManagerViewDelegate::new((960, 680));
    let Some(view) = browser_view_create(
        Some(&mut client),
        Some(&cef_str(MANAGER_URL)),
        Some(&BrowserSettings::default()),
        None,
        None,
        Some(&mut delegate),
    ) else {
        tracing::error!("could not create the extensions window");
        return;
    };
    let mut delegate = ManagerDelegate::new(view);
    window::install_linux_window_properties(&mut delegate);
    s.extensions.manager = window_create_top_level(Some(&mut delegate));
}

/// `chrome://extensions` does not work in a tab, so it is not opened in one.
pub fn takes(url: &str) -> bool {
    let ours = !ferrite_mcp::edition::MCP_EDITION && url.starts_with("chrome://extensions");
    if ours {
        later(open_manager);
    }
    ours
}

pub fn open_store(s: &mut State, win: WinId) {
    if has_extensions(s, win) {
        tabs::new_tab(s, win, STORE_URL, tabs::NewTab::foreground());
    }
}

/// The client of windows that Chromium makes by itself.
pub fn stray_client() -> Client {
    super::handlers::make_client(super::handlers::ClientKind::Stray)
}

/// Such a window is there. If it shows nothing of interest it goes away here.
pub fn stray(browser: Browser) {
    let url = browser.main_frame().map(|f| from_userfree(&f.url()));
    tracing::debug!("Chromium made a window of its own ({url:?})");
    engine::post_local_delayed(1500, move || close_stray(&browser));
}

/// It wants to show a page: that becomes a tab.
pub fn stray_page(browser: Browser, url: String) {
    tracing::debug!("... for {url}");
    later(move |s| {
        manager_link(s, &url);
        engine::post_local(move || close_stray(&browser));
    });
}

fn close_stray(browser: &Browser) {
    if browser.is_valid() != 0 {
        if let Some(host) = browser.host() {
            host.close_browser(1);
        }
    }
}

/// A link in the window "Extensions": a tab in the user's window.
pub fn manager_link(s: &mut State, url: &str) {
    let own_page = url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "chrome-extension" && may_open(url, u.host_str().unwrap_or(""))
    });
    if !own_page && !may_open(url, "") {
        return;
    }
    let usable = |w: &WinId| {
        s.windows
            .get(w)
            .is_some_and(|w| !w.closing && offered(w.private, w.ai.is_some()))
    };
    let last = s.last_window_focus.filter(usable);
    let any = s.windows.keys().copied().find(usable);
    match last.or(any) {
        Some(win) => {
            // Extensions live in the profile's own logins.
            let opts = tabs::NewTab {
                workspace: super::workspaces::own_logins(
                    s,
                    s.windows.get(&win).map_or(1, |w| w.workspace),
                )
                .then_some(ferrite_core::workspaces::DEFAULT_ID),
                ..Default::default()
            };
            tabs::new_tab(s, win, url, opts);
            window::raise(s, win);
        }
        None => {
            window::open_window(s, window::WindowInit::normal(vec![url.to_string()]));
        }
    }
}

wrap_browser_view_delegate! {
    struct ManagerViewDelegate {
        size: (i32, i32),
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: self.size.0, height: self.size.1 }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::CHROME
        }
    }
}

wrap_window_delegate! {
    struct ManagerDelegate {
        view: BrowserView,
    }

    impl ViewDelegate {
        fn minimum_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 480, height: 320 }
        }
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 960, height: 680 }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            window.set_to_fill_layout();
            window.add_child_view(Some(&mut View::from(&self.view)));
            window.set_title(Some(&cef_str("Extensions - Ferrite")));
            window.show();
            window::set_wm_class(window);
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            later(|s| {
                s.extensions.manager = None;
                s.maybe_quit();
            });
        }

        fn can_close(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            let host = self.view.browser().and_then(|b| b.host());
            host.map_or(1, |h| h.try_close_browser())
        }

        fn can_resize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::CHROME
        }
    }
}
