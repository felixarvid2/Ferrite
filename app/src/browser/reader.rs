//! Reader view.
//!
//! Readability.js reads the page in an isolated world (the page's scripts can
//! neither see it nor change what it does). Its result is reduced to an
//! allow-list and written out in Rust (`ferrite_core::reader`), and shown
//! under `ferrite-reader://`, an origin of its own:
//!
//! * it is not `ferrite://`, so the JSON API refuses it (see `scheme`);
//! * its CSP allows no script at all;
//! * the address carries an unguessable token, and only main frames load it.
//!
//! So a mistake in the cleaning would still not give page text the browser's
//! privileges. Articles are kept in memory, per tab.

use super::{assets, cdp, later, State, TabId, WinId};
use crate::engine::{self, cef_str, READER_SCHEME};
use cef::*;
use ferrite_core::i18n::tr;
use ferrite_core::reader::{render, Article, Prefs};
use ferrite_core::settings::Theme;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

const READABILITY: &str = include_str!("../../../resources/reader/Readability.js");
const READERABLE: &str = include_str!("../../../resources/reader/Readability-readerable.js");
const EXTRACT: &str = include_str!("../../../resources/reader/extract.js");
const WORLD: &str = "ferrite-reader";
const TIMEOUT_MS: i64 = 8000;
/// Articles kept for a tab's back and forward.
const PER_TAB: usize = 10;
const HOST: &str = "article";

pub const CSP: &str = "default-src 'none'; script-src 'none'; style-src 'self'; font-src 'self'; \
    img-src http: https:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

struct Entry {
    token: String,
    tab: TabId,
    private: bool,
    url: String,
    article: Arc<Article>,
}

struct Store {
    entries: Vec<Entry>,
    /// Normal and private windows' looks.
    prefs: [Prefs; 2],
    dark: Option<bool>,
}

/// Read by the scheme handler on the IO thread.
static STORE: Mutex<Store> = Mutex::new(Store {
    entries: Vec::new(),
    prefs: [Prefs {
        size: ferrite_core::reader::DEFAULT_SIZE,
        font: ferrite_core::reader::Font::Serif,
        width: ferrite_core::reader::Width::Medium,
        look: ferrite_core::reader::Look::Auto,
    }; 2],
    dark: None,
});

fn store() -> std::sync::MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn is_reader(url: &str) -> bool {
    url.starts_with("ferrite-reader:")
}

fn token_of(url: &str) -> Option<&str> {
    url.strip_prefix("ferrite-reader://")?
        .strip_prefix(HOST)?
        .strip_prefix('/')?
        .split(['?', '#'])
        .next()
}

/// The token and the original address behind a reader address of `tab`.
pub fn shown_at(url: &str, tab: TabId) -> Option<(String, String)> {
    let token = token_of(url)?;
    let store = store();
    let entry = store
        .entries
        .iter()
        .find(|e| e.token == token && e.tab == tab)?;
    Some((entry.token.clone(), entry.url.clone()))
}

/// The tab is gone (or its browser): so are its articles.
pub fn forget(tab: TabId) {
    store().entries.retain(|e| e.tab != tab);
}

/// Ordinary web pages of tabs that no AI has a hand in.
pub fn offered(s: &State, tab: TabId) -> bool {
    !ferrite_mcp::edition::MCP_EDITION
        && s.tabs.get(&tab).is_some_and(|t| {
            t.ai == ferrite_mcp::policy::Control::None
                && !t.from_ai
                && !t.crashed
                && s.windows.get(&t.win).is_some_and(|w| w.ai.is_none())
                && (t.url.starts_with("http://") || t.url.starts_with("https://"))
        })
}

/// The look for a window.
pub fn prefs(s: &State, private: bool) -> Prefs {
    s.private_reader
        .filter(|_| private)
        .unwrap_or(s.settings.reader)
}

/// Tell the scheme handler how pages look now.
pub fn publish(s: &State) {
    let mut store = store();
    store.prefs = [prefs(s, false), prefs(s, true)];
    store.dark = match s.settings.theme {
        Theme::Dark => Some(true),
        Theme::Light => Some(false),
        Theme::System => None,
    };
}

/// The settings or the choices in the reader bar changed: restyle open pages.
pub fn restyle(s: &mut State) {
    publish(s);
    let tabs: Vec<TabId> = s
        .tabs
        .values()
        .filter(|t| t.reader.is_some())
        .map(|t| t.id)
        .collect();
    for tab in tabs {
        apply_look(s, tab);
    }
    s.mark_all_dirty();
}

/// Set the look on the page shown (also after back and forward, when
/// Chromium may show a page it kept).
pub fn apply_look(s: &State, tab: TabId) {
    let Some(t) = s.tabs.get(&tab) else { return };
    let Some(frame) = t.main_frame() else { return };
    let dark = store().dark;
    let attrs = prefs(s, s.is_private(t.win)).attributes(dark);
    // Our own names and values; the page's CSP does not apply to this.
    let code: String = attrs
        .iter()
        .map(|(k, v)| format!("document.documentElement.setAttribute('data-{k}','{v}');"))
        .collect();
    frame.execute_java_script(Some(&cef_str(&code)), Some(&cef_str("")), 0);
}

/// Change the look from the reader bar. A private window's choice is kept in
/// memory only.
pub fn set_prefs(s: &mut State, win: WinId, patch: &Value) -> anyhow::Result<()> {
    let private = s.is_private(win);
    let mut next = serde_json::to_value(prefs(s, private))?;
    if let (Some(next), Some(patch)) = (next.as_object_mut(), patch.as_object()) {
        next.extend(patch.clone());
    }
    let mut next: Prefs = serde_json::from_value(next)?;
    next.size = ferrite_core::reader::snap_size(next.size);
    if private {
        s.private_reader = Some(next);
    } else {
        s.settings.reader = next;
        s.save_settings();
    }
    restyle(s);
    Ok(())
}

pub fn toggle(s: &mut State, win: WinId) {
    let Some(tab) = s.active_tab(win) else { return };
    if s.tabs.get(&tab).is_some_and(|t| t.reader.is_some()) {
        leave(s, tab);
    } else {
        open(s, tab);
    }
}

pub fn leave(s: &mut State, tab: TabId) {
    let Some(t) = s.tabs.get(&tab) else { return };
    if t.reader.is_none() {
        return;
    }
    match (&t.browser, t.can_back) {
        (Some(b), true) => b.go_back(),
        _ => {
            let url = t.url.clone();
            super::tabs::load_url(s, tab, &url);
        }
    }
}

/// One DevTools call; `next` runs once with its answer. Posted, so that it
/// never runs while the state is borrowed (the answer may come at once).
fn step(
    browser: Browser,
    method: &'static str,
    params: Value,
    next: impl FnOnce(Browser, Option<Value>) + 'static,
) {
    engine::post_local(move || {
        let mut target = browser.clone();
        let next = Rc::new(RefCell::new(Some(next)));
        let on_answer = next.clone();
        let again = browser.clone();
        let sent = cdp::request(
            &mut target,
            method,
            params,
            TIMEOUT_MS,
            Box::new(move |_, r| {
                let next = on_answer.borrow_mut().take();
                if let Some(next) = next {
                    next(again, r.ok());
                }
            }),
        );
        if sent.is_none() {
            let next = next.borrow_mut().take();
            if let Some(next) = next {
                next(browser, None);
            }
        }
    });
}

/// Run `script` in our own world of the main frame.
fn run(browser: Browser, script: String, done: impl FnOnce(Option<Value>) + 'static) {
    step(
        browser,
        "Page.getFrameTree",
        json!({}),
        move |browser, r| {
            let Some(frame) = r.and_then(|v| v.pointer("/frameTree/frame/id").cloned()) else {
                return done(None);
            };
            let params = json!({ "frameId": frame, "worldName": WORLD });
            step(
                browser,
                "Page.createIsolatedWorld",
                params,
                move |browser, r| {
                    let Some(context) = r.and_then(|v| v.get("executionContextId").cloned()) else {
                        return done(None);
                    };
                    let params = json!({ "expression": script, "contextId": context, "returnByValue": true });
                    step(browser, "Runtime.evaluate", params, move |_, r| {
                        done(r.and_then(|v| v.pointer("/result/value").cloned()))
                    });
                },
            );
        },
    );
}

/// Does the page look like an article? Shows the button if so.
pub fn check(s: &mut State, tab: TabId) {
    if !offered(s, tab) {
        return;
    }
    let Some(t) = s.tabs.get(&tab) else { return };
    let (Some(browser), url) = (t.browser.clone(), t.url.clone()) else {
        return;
    };
    let script = format!("(() => {{\n{READERABLE}\nreturn isProbablyReaderable(document);\n}})()");
    run(browser, script, move |answer| {
        let readerable = answer.and_then(|v| v.as_bool()).unwrap_or(false);
        later(move |s| {
            let Some(t) = s.tabs.get_mut(&tab) else {
                return;
            };
            if t.url != url || t.reader.is_some() || t.readerable == readerable {
                return;
            }
            t.readerable = readerable;
            let win = t.win;
            s.mark_dirty(win);
        });
    });
}

fn open(s: &mut State, tab: TabId) {
    if !offered(s, tab) {
        return;
    }
    let Some(t) = s.tabs.get(&tab) else { return };
    let (Some(browser), url) = (t.browser.clone(), t.url.clone()) else {
        return;
    };
    let script = format!("(() => {{\n{READABILITY}\n{EXTRACT}\n}})()");
    run(browser, script, move |answer| {
        let article = answer
            .as_ref()
            .and_then(Value::as_str)
            .and_then(Article::parse);
        later(move |s| show(s, tab, &url, article));
    });
}

fn show(s: &mut State, tab: TabId, url: &str, article: Option<Article>) {
    // The tab may have moved on, or been handed to an AI, meanwhile.
    if !offered(s, tab) {
        return;
    }
    let Some(t) = s.tabs.get(&tab) else { return };
    if t.url != url || t.reader.is_some() {
        return;
    }
    let (win, frame) = (t.win, t.main_frame());
    let Some(article) = article else {
        s.ui_call(win, "toast", &json!(tr("No article found on this page")));
        return;
    };
    let (Some(frame), Some(token)) = (frame, ferrite_mcp::http::new_token()) else {
        return;
    };
    publish(s);
    let target = format!("{READER_SCHEME}://{HOST}/{token}");
    {
        let mut store = store();
        let mine = store.entries.iter().filter(|e| e.tab == tab).count();
        if mine >= PER_TAB {
            if let Some(oldest) = store.entries.iter().position(|e| e.tab == tab) {
                store.entries.remove(oldest);
            }
        }
        store.entries.push(Entry {
            token,
            tab,
            private: s.is_private(win),
            url: url.to_string(),
            article: Arc::new(article),
        });
    }
    frame.load_url(Some(&cef_str(&target)));
}

/// What the scheme handler answers for `ferrite-reader://article<path>`:
/// (MIME type, body). Called on the IO thread.
pub fn resource(path: &str) -> Option<(&'static str, Vec<u8>)> {
    let name = path.strip_prefix('/')?;
    if name == "reader.css" || name.starts_with("fonts/") {
        return Some((assets::mime_for(name), assets::get(name)?));
    }
    let (article, url, prefs, dark) = {
        let store = store();
        let entry = store.entries.iter().find(|e| e.token == name)?;
        let prefs = store.prefs[usize::from(entry.private)];
        (entry.article.clone(), entry.url.clone(), prefs, store.dark)
    };
    let page = render(&article, &url, &prefs.attributes(dark));
    Some(("text/html", page.into_bytes()))
}
