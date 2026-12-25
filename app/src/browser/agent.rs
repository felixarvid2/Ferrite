//! The panel of the system's AI agent: goose of the LFS build
//! (https://github.com/felixarvid2/LFS), as its terminal and file manager have
//! one. Only there when `/etc/ai/agent.toml` exists.
//!
//! By itself the agent cannot reach the browser (the user can let it, see
//! `drive.rs`). It gets the question and, unless the
//! user says otherwise, the text of the page in the active tab, read at the
//! moment of asking. Secrets are taken out first (`ferrite_core::agent`).
//!
//! Each window has its own conversation, over its own connection. Private and
//! AI windows have none: goose keeps its conversations on disk.

use super::drive::{self, Drive};
use super::mcp::{self, Who};
use super::{cdp, context_menu, later, tabs, window, with_state, State, Tab, TabId, WinId};
use crate::engine::{self, cef_str};
use anyhow::{anyhow, bail, Result};
use cef::*;
use ferrite_core::agent::acp::{Command, Event, Verdict};
use ferrite_core::agent::chat::{Chat, Do, Status};
use ferrite_core::agent::link::Link;
use ferrite_core::agent::question::Page;
use ferrite_core::agent::setup::{self, Setup};
use ferrite_core::i18n::{tf, tr};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;

/// Longest question, in characters.
const MAX_QUESTION: usize = 20_000;
/// The page is cut in the page already; what is sent is shorter still.
const MAX_READ: usize = 100_000;
/// Answers arrive in small pieces; the panel is told at most this often.
const PUSH_MS: i64 = 40;
const READ_TIMEOUT_MS: i64 = 5_000;
const WORLD: &str = "ferrite-agent";

/// The agent's side of a window.
#[derive(Default)]
pub struct Side {
    pub view: Option<BrowserView>,
    pub browser: Option<Browser>,
    pub open: bool,
    /// The page has loaded and can be told of changes.
    ready: bool,
    focus_when_ready: bool,
    chat: Chat,
    link: Option<Link>,
    /// Set once the agent has been allowed to control the browser.
    pub drive: Option<Drive>,
    /// Which connection; events from older ones are late.
    turn: u64,
    /// The question whose page is being read.
    reading: Option<u64>,
    asks: u64,
    setup: Option<Setup>,
    push_scheduled: bool,
    /// What the panel was last told about the tab and the look.
    context: Value,
}

/// Whether this computer has the agent. Looked up once.
pub fn here() -> bool {
    static HERE: OnceLock<bool> = OnceLock::new();
    *HERE.get_or_init(setup::installed)
}

/// Whether a window of this kind has the panel.
pub fn offered(private: bool, ai: bool) -> bool {
    here() && !private && !ai
}

/// Whether the window of this browser has the panel.
pub fn offered_to(s: &State, browser_id: i32) -> bool {
    s.win_of_browser(browser_id)
        .and_then(|w| s.windows.get(&w))
        .is_some_and(|w| offered(w.private, w.ai.is_some()))
}

pub fn toggle(s: &mut State, win: WinId) {
    if s.windows.get(&win).is_some_and(|w| w.agent.open) {
        close(s, win);
    } else {
        open(s, win);
    }
}

pub fn open(s: &mut State, win: WinId) {
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    if !offered(w.private, w.ai.is_some()) {
        return;
    }
    if !w.agent.open {
        w.agent.setup = Setup::load().ok();
        window::show_agent(s, win, true);
    }
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    if let Some(view) = &w.agent.view {
        view.request_focus();
    }
    if w.agent.ready {
        call(&w.agent, "focusInput", &Value::Null);
    } else {
        w.agent.focus_when_ready = true;
    }
}

/// Hides the panel. The conversation goes on.
fn close(s: &mut State, win: WinId) {
    window::show_agent(s, win, false);
    let view = s
        .active_tab(win)
        .and_then(|t| s.tabs.get(&t))
        .and_then(|t| t.view.clone());
    if let Some(view) = view {
        view.request_focus();
    }
}

/// The panel's commands (`agent_*` in the JSON API). `api::handle` has made
/// sure that the panel is the one asking.
pub fn handle(s: &mut State, win: WinId, command: &str, args: &Value) -> Result<Value> {
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("missing string argument '{key}'"))
    };
    let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
    let context = context(s, win);
    let side = side_of(s, win).ok_or_else(|| anyhow!("no window"))?;
    match command {
        "ready" => {
            side.ready = true;
            side.context = context.clone();
            if std::mem::take(&mut side.focus_when_ready) {
                later(move |s| {
                    if let Some(w) = s.windows.get(&win) {
                        call(&w.agent, "focusInput", &Value::Null);
                    }
                });
            }
            let mut all = side.chat.full_update();
            finish_update(side, &mut all);
            merge(&mut all, context);
            return Ok(all);
        }
        "ask" => ask(s, win, text("text")?, flag("page"), flag("ready_made"))?,
        "stop" => {
            side.reading = None;
            for c in side.chat.stop() {
                side.send(c);
            }
            if matches!(side.chat.status, Status::Off) {
                side.hang_up();
            }
            push(s, win);
        }
        "new" => {
            side.reading = None;
            side.hang_up();
            side.chat.clear();
            // The next one starts without control of the browser.
            drive::end(s, win);
            push_context(s, win);
            push(s, win);
        }
        "answer" => {
            // Only the question that was on the screen is answered.
            let id = args.get("id").and_then(Value::as_u64).unwrap_or(0);
            let verdict = match (flag("allow"), flag("remember")) {
                (false, _) => Verdict::Deny,
                (true, false) => Verdict::Once,
                (true, true) => Verdict::Always,
            };
            if let Some(c) = side.chat.answer(id, verdict) {
                side.send(c);
            }
            push(s, win);
            push_context(s, win);
        }
        "ask_again" => {
            drive::forget_all(s, win);
            push_context(s, win);
        }
        "control" => {
            if flag("on") {
                drive::turn_on(s, win).map_err(|e| anyhow!(e))?;
            } else {
                drive::turn_off(s, win);
                push(s, win);
            }
            push_context(s, win);
        }
        "hand_over" => {
            // There or back, and only the tab that the panel showed.
            let tab = args.get("tab").and_then(Value::as_u64);
            let tab = s.active_tab(win).filter(|t| Some(u64::from(*t)) == tab);
            if let Some(tab) = tab {
                let handed = mcp::menu_state(s, Who::Agent(win), tab);
                if handed == Some(!flag("on")) {
                    mcp::toggle(s, Who::Agent(win), tab);
                }
            }
            push_context(s, win);
        }
        "sent" => {
            let entry = args.get("entry").and_then(Value::as_u64).unwrap_or(0) as usize;
            let sent = side.chat.sent(entry).unwrap_or_default();
            return Ok(json!({ "text": sent }));
        }
        "copy" => context_menu::copy_text(text("text")?),
        "open" => {
            let url = url::Url::parse(text("url")?)?;
            if !matches!(url.scheme(), "http" | "https") {
                bail!(tr("only web pages can be opened"));
            }
            tabs::new_tab(s, win, url.as_str(), tabs::NewTab::foreground());
        }
        "close" => close(s, win),
        other => bail!("unknown command 'agent_{other}'"),
    }
    Ok(Value::Null)
}

impl Side {
    fn send(&mut self, c: Command) {
        match (c, &mut self.drive, &self.link) {
            (Command::Verdict { ticket, verdict }, Some(drive), _) => {
                drive.answered(ticket, verdict);
            }
            (c, _, Some(link)) => link.send(c),
            _ => {}
        }
    }

    pub fn setup(&self) -> Option<&Setup> {
        self.setup.as_ref()
    }

    pub fn at_work(&self) -> bool {
        self.chat.at_work()
    }

    pub fn round(&self) -> u64 {
        self.chat.round()
    }

    /// Ask the user on behalf of the browser (`drive.rs`).
    pub fn ask_user(&mut self, ticket: u64, title: &str, details: &str, remember: Option<&str>) {
        self.chat.ask_browser(ticket, title, details, remember);
    }

    pub fn withdraw(&mut self, ticket: u64) {
        self.chat.withdraw(ticket);
    }

    fn hang_up(&mut self) {
        self.link = None;
        self.turn += 1;
    }
}

fn side_of(s: &mut State, win: WinId) -> Option<&mut Side> {
    s.windows.get_mut(&win).map(|w| &mut w.agent)
}

// ------------------------------------------------------------- asking ----

fn ask(s: &mut State, win: WinId, question: &str, page: bool, ready_made: bool) -> Result<()> {
    let question = question.trim().to_string();
    if question.is_empty() {
        bail!(tr("write a question first"));
    }
    if question.chars().count() > MAX_QUESTION {
        bail!(tr("the question is too long"));
    }
    // Read again for every question: the rules may have changed.
    let setup = Setup::load().map_err(|e| anyhow!(tf("Nothing was sent: {e}", &[("e", &e)])))?;
    setup.redactor().map_err(|e| {
        anyhow!(tf(
            "Nothing was sent: the privacy rules cannot be read: {e}",
            &[("e", &e)]
        ))
    })?;
    let tab = page.then(|| s.active_tab(win)).flatten();
    let shared = tab
        .and_then(|t| s.tabs.get(&t))
        .filter(|t| shareable(t, Some(&setup)).is_ok_and(|yes| yes))
        .and_then(|t| Some((t.id, t.browser.clone()?)));
    let Some(side) = side_of(s, win) else {
        bail!("no window");
    };
    if side.reading.is_some() || side.chat.busy() {
        bail!(tr("the agent is still answering"));
    }
    side.setup = Some(setup);
    side.asks += 1;
    let ask = side.asks;
    side.reading = Some(ask);
    match shared {
        None => {
            later(move |s| asked(s, win, ask, question, Ok(None), ready_made));
        }
        Some((tab, browser)) => read_page(browser, move |page| {
            later(move |s| {
                let page = page.and_then(|p| still_shareable(s, win, tab, p));
                asked(s, win, ask, question, page.map(Some), ready_made);
            });
        }),
    }
    push(s, win);
    Ok(())
}

/// The page has been read (or none was wanted): the question can go.
fn asked(
    s: &mut State,
    win: WinId,
    ask: u64,
    question: String,
    page: Result<Option<Page>, String>,
    ready_made: bool,
) {
    let approval = s.settings.agent_approval;
    let Some(side) = side_of(s, win) else { return };
    if side.reading != Some(ask) {
        return; // stopped meanwhile
    }
    side.chat.approval = approval;
    side.reading = None;
    let redactor = side
        .setup
        .as_ref()
        .ok_or_else(|| tr("no settings").to_string())
        .and_then(Setup::redactor);
    let action = match (page, redactor) {
        (Ok(page), Ok(redactor)) => side.chat.ask(
            &question,
            page.as_ref(),
            &redactor,
            setup::locale().as_deref(),
            ready_made,
            side.drive.as_ref().and_then(Drive::browser),
        ),
        (Err(why), _) | (_, Err(why)) => {
            let text = tf("Nothing was sent: {why}", &[("why", &why)]);
            side.chat.problem(format!("{text}\n“{question}”"));
            None
        }
    };
    match action {
        Some(Do::Connect) => connect(side, win),
        Some(Do::Send(c)) => side.send(c),
        None => {}
    }
    push(s, win);
}

fn connect(side: &mut Side, win: WinId) {
    side.hang_up();
    let turn = side.turn;
    let browser = side.drive.as_ref().and_then(Drive::browser);
    let url = side.setup.as_ref().map(|s| s.url.clone());
    match (url, setup::secret()) {
        (Some(url), Ok(secret)) => {
            side.link = Some(Link::connect(url, secret, browser, move |event| {
                // On the connection's thread.
                engine::post_ui(move || {
                    with_state(|s| heard(s, win, turn, event));
                });
            }));
        }
        (_, secret) => {
            let why = secret.err().unwrap_or_else(|| tr("no settings").into());
            side.chat.on_event(Event::Lost(why));
        }
    }
}

fn heard(s: &mut State, win: WinId, turn: u64, event: Event) {
    let approval = s.settings.agent_approval;
    let Some(side) = side_of(s, win) else { return };
    if side.turn != turn {
        return;
    }
    let lost = matches!(event, Event::Lost(_));
    side.chat.approval = approval;
    let was_open = side.chat.is_open();
    for c in side.chat.on_event(event) {
        side.send(c);
    }
    if lost {
        side.hang_up();
        // The conversation is over for goose, and so is what was allowed in
        // it. The user turns the switch on again if it is still wanted.
        if was_open {
            let was_on = side.drive.as_ref().is_some_and(|d| d.browser().is_some());
            if was_on {
                side.chat.control_ended();
            }
            drive::end(s, win);
            push_context(s, win);
        }
    }
    push(s, win);
}

// ----------------------------------------------------------- the page ----

/// A file:// address as a path on this computer.
fn local_path(url: &str) -> Option<PathBuf> {
    url::Url::parse(url)
        .ok()
        .filter(|u| u.scheme() == "file")
        .and_then(|u| u.to_file_path().ok())
}

/// Whether the page at `url` may be shared: `Ok(false)` when it is no page
/// that could be (New Tab, settings), or why not.
fn may_share(url: &str, setup: Option<&Setup>) -> Result<bool, &'static str> {
    if url.starts_with("http://") || url.starts_with("https://") {
        return Ok(true);
    }
    if !url.starts_with("file:") {
        return Ok(false);
    }
    match (local_path(url), setup) {
        (Some(path), Some(setup)) if !setup.hides(&path) => Ok(true),
        _ => Err(tr("This file is kept from the agent.")),
    }
}

fn shareable(t: &Tab, setup: Option<&Setup>) -> Result<bool, &'static str> {
    if t.reader.is_some() {
        return Ok(false);
    }
    match may_share(&t.url, setup)? {
        true if t.crashed || t.browser.is_none() => Err(tr("The page is not loaded.")),
        yes => Ok(yes),
    }
}

/// The page that was read is the one that answers for itself: the tab may
/// have gone on to another address since the question was asked.
fn still_shareable(s: &State, win: WinId, tab: TabId, page: Page) -> Result<Page, String> {
    let setup = s.windows.get(&win).and_then(|w| w.agent.setup.as_ref());
    if s.tabs.get(&tab).map(|t| t.win) != Some(win) {
        return Err(tr("the tab was closed.").into());
    }
    match may_share(&page.url, setup) {
        Ok(true) => Ok(page),
        Ok(false) => Err(tr("the page cannot be shared.").into()),
        Err(why) => Err(why.into()),
    }
}

/// What a person sees on the page. Runs in a world of its own, so the page's
/// scripts cannot change what the functions do. Values of fields (passwords)
/// are not part of `innerText`.
fn read_script() -> String {
    format!(
        "(() => {{ const cut = v => typeof v === 'string' ? v.slice(0, {MAX_READ}) : ''; \
         const b = document.body || document.documentElement; \
         return {{ url: location.href, title: cut(document.title), \
         selection: cut(String(getSelection() || '')), text: cut(b && b.innerText) }}; }})()"
    )
}

fn read_page(browser: Browser, done: impl FnOnce(Result<Page, String>) + 'static) {
    cdp_step(
        browser,
        "Page.getFrameTree",
        json!({}),
        |browser, r| match r.map(|v| v.pointer("/frameTree/frame/id").cloned()) {
            Ok(Some(frame)) => cdp_step(
                browser,
                "Page.createIsolatedWorld",
                json!({ "frameId": frame, "worldName": WORLD }),
                |browser, r| match r.map(|v| v.get("executionContextId").cloned()) {
                    Ok(Some(context)) => cdp_step(
                        browser,
                        "Runtime.evaluate",
                        json!({ "expression": read_script(), "contextId": context, "returnByValue": true }),
                        |_, r| done(r.and_then(|v| page_of(&v))),
                    ),
                    _ => done(Err(unreadable())),
                },
            ),
            _ => done(Err(unreadable())),
        },
    );
}

fn unreadable() -> String {
    tr("the page could not be read.").into()
}

fn page_of(answer: &Value) -> Result<Page, String> {
    let get = |key: &str| {
        answer
            .pointer("/result/value")
            .and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let url = get("url").ok_or_else(unreadable)?;
    Ok(Page {
        url,
        title: get("title").unwrap_or_default(),
        selection: get("selection").unwrap_or_default(),
        text: get("text").unwrap_or_default(),
    })
}

/// One DevTools call; `next` runs once with its answer. Posted, so that it
/// never runs while the state is borrowed (the answer may come at once).
fn cdp_step(
    browser: Browser,
    method: &'static str,
    params: Value,
    next: impl FnOnce(Browser, Result<Value, String>) + 'static,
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
            READ_TIMEOUT_MS,
            Box::new(move |_, r| {
                let next = on_answer.borrow_mut().take();
                if let Some(next) = next {
                    next(again, r);
                }
            }),
        );
        if sent.is_none() {
            let next = next.borrow_mut().take();
            if let Some(next) = next {
                next(browser, Err(unreadable()));
            }
        }
    });
}

// ---------------------------------------------------- telling the panel ----

/// Call `window.ferrite.<method>(arg)` in the panel.
fn call(side: &Side, method: &str, arg: &Value) {
    if let Some(frame) = side.browser.as_ref().and_then(|b| b.main_frame()) {
        // JSON is a valid JavaScript expression; method names are ours.
        let code = format!("window.ferrite && window.ferrite.{method}({arg});");
        frame.execute_java_script(Some(&cef_str(&code)), Some(&cef_str("")), 0);
    }
}

/// Reading the page counts as working on the question.
fn finish_update(side: &Side, update: &mut Value) {
    if let (Some(_), Some(o)) = (side.reading, update.as_object_mut()) {
        o.insert("status".into(), json!("working"));
    }
}

fn merge(into: &mut Value, from: Value) {
    if let (Some(into), Value::Object(from)) = (into.as_object_mut(), from) {
        into.extend(from);
    }
}

/// Tell the panel what is new in the conversation, soon.
pub fn push(s: &mut State, win: WinId) {
    let Some(side) = side_of(s, win) else { return };
    if std::mem::replace(&mut side.push_scheduled, true) {
        return;
    }
    engine::post_local_delayed(PUSH_MS, move || {
        with_state(|s| {
            let Some(side) = side_of(s, win) else { return };
            side.push_scheduled = false;
            if !side.ready {
                return; // it asks for everything when it is
            }
            let mut update = side
                .chat
                .take_update()
                .unwrap_or_else(|| json!({ "status": side.chat.status }));
            finish_update(side, &mut update);
            call(side, "onAgent", &update);
        });
    });
}

/// The active tab, who answers, and the look.
fn context(s: &State, win: WinId) -> Value {
    let Some(w) = s.windows.get(&win) else {
        return Value::Null;
    };
    let setup = w.agent.setup.as_ref();
    let page = w.active.and_then(|t| s.tabs.get(&t)).and_then(|t| {
        let share = shareable(t, setup);
        if share == Ok(false) {
            return None;
        }
        let host = url::Url::parse(&t.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string));
        Some(json!({
            "title": if t.title.is_empty() { &t.url } else { &t.title },
            "host": host.unwrap_or_else(|| "file".into()),
            "ok": share.is_ok(),
            "why": share.err(),
        }))
    });
    // Whether the tab in front can be handed over (false) or has been (true).
    let handed = w
        .active
        .and_then(|t| mcp::menu_state(s, Who::Agent(win), t));
    json!({
        "control": { "on": drive::is_on(s, win), "why": drive::obstacle(s, win),
                     "handed": handed, "tab": w.active, "allowed": drive::allowed(s, win) },
        "approval": s.settings.agent_approval,
        "page": page,
        "provider": setup.map_or_else(|| Some(tr("the agent")), |s| s.provider.as_deref()),
        "theme": s.settings.theme,
        "color_theme": s.settings.color_theme,
    })
}

/// Tell the panel when the active tab or the look has changed.
pub fn push_context(s: &mut State, win: WinId) {
    if !s
        .windows
        .get(&win)
        .is_some_and(|w| w.agent.open && w.agent.ready)
    {
        return;
    }
    let context = context(s, win);
    let Some(side) = side_of(s, win) else { return };
    if side.context != context {
        call(side, "onAgent", &context);
        side.context = context;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_pages_may_be_shared() {
        let setup = Setup::parse("", false).unwrap();
        let may = |url: &str| may_share(url, Some(&setup));
        assert_eq!(may("https://example.com/"), Ok(true));
        assert_eq!(may("http://localhost:8080/"), Ok(true));
        assert_eq!(may("file:///usr/share/doc/a.html"), Ok(true));
        for own in [
            "ferrite://settings/",
            "ferrite://newtab/",
            "about:blank",
            "",
            "view-source:https://example.com/",
            "data:text/html,x",
            "chrome://version",
        ] {
            assert_eq!(may(own), Ok(false), "{own}");
        }
        assert!(may("file:///root/x.txt").is_err());
        assert!(may("file:///home/a/.ssh/config").is_err());
        assert!(may("file:///home/a/%2e%73sh/config").is_err());
        assert!(may("file:///usr/../root/x").is_err());
        // Without the rules no file is shared.
        assert!(may_share("file:///usr/share/doc/a.html", None).is_err());
    }

    #[test]
    fn what_the_page_says_is_checked() {
        let v = json!({ "result": { "value": { "url": "https://a.example/", "title": 3, "text": "x" } } });
        let p = page_of(&v).unwrap();
        assert_eq!((p.title.as_str(), p.text.as_str()), ("", "x"));
        assert!(page_of(&json!({ "exceptionDetails": {} })).is_err());
    }
}
