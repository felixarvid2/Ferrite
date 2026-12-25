//! Browser application state: windows, tabs and the services behind them.
//!
//! All state lives on the CEF UI thread in a thread-local [`State`]. CEF
//! callbacks never touch it directly while CEF may be calling back into us;
//! instead they post closures ([`later`]) that run on a clean stack. This
//! avoids re-entrancy panics when a CEF call synchronously triggers another
//! callback.

pub mod agent;
pub mod api;
pub mod assets;
pub mod cdp;
pub mod commands;
pub mod confirm;
pub mod context_menu;
pub mod downloads;
pub mod drive;
pub mod extension_hub;
pub mod extensions;
pub mod forms;
pub mod groups;
pub mod handlers;
pub mod import;
pub mod inject;
pub mod mcp;
pub mod menu;
pub mod passwords;
pub mod permissions;
pub mod prefs;
pub mod reader;
pub mod scheme;
pub mod session;
pub mod spellcheck;
pub mod suggest;
pub mod sync;
pub mod tabs;
pub mod theme;
pub mod updates;
pub mod window;
pub mod workspaces;
pub mod zoom;

use crate::engine::{self, cef_str};
use crate::LaunchOptions;
use cef::*;
use ferrite_core::{
    closed_tabs::ClosedTabs, db::Database, profile::ProfilePaths, settings::Settings,
    tab_groups::Group, workspaces::Workspaces,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

pub type WinId = u32;
pub type TabId = u32;

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

pub fn next_id() -> u32 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub const NEW_TAB_URL: &str = "ferrite://newtab/";

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct FindState {
    pub open: bool,
    pub text: String,
    pub count: i32,
    pub active: i32,
}

pub struct Tab {
    pub id: TabId,
    pub win: WinId,
    /// Created lazily: restored background tabs get a view on first activation.
    pub view: Option<BrowserView>,
    pub browser: Option<Browser>,
    pub url: String,
    pub title: String,
    pub favicon: Option<String>,
    pub loading: bool,
    pub progress: f64,
    pub can_back: bool,
    pub can_forward: bool,
    pub pinned: bool,
    pub crashed: bool,
    pub closing: bool,
    pub zoom_percent: u32,
    pub zoom_default: u32,
    /// Set while the tab shows the reader view of `url` (the token).
    pub reader: Option<String>,
    /// The page looks like an article.
    pub readerable: bool,
    pub find: FindState,
    pub media_video: bool,
    pub media_audio: bool,
    pub cert_error: bool,
    /// Last time the tab was shown (ms); used for tab sleeping.
    pub last_active: i64,
    /// The browser is being closed to free memory; the tab stays.
    pub discarding: bool,
    /// Result of the TLS check for the current page (https only).
    pub secure: Option<bool>,
    /// Under AI control (MCP)? See `mcp.rs`.
    pub ai: ferrite_mcp::policy::Control,
    /// Whose AI, while `ai` is not `None`.
    pub ai_who: mcp::Who,
    /// The user took control back (MCP edition: no automatic re-grant).
    pub ai_taken_back: bool,
    /// A page the AI controlled opened it: no downloads, until the user takes
    /// it somewhere else.
    pub from_ai: bool,
    /// Counts loads started in this tab (the MCP tools wait on it).
    pub load_seq: u64,
    /// The workspace it is in (see `workspaces.rs`).
    pub workspace: u32,
    /// Its tab group, one of its workspace's in the same window.
    pub group: Option<u32>,
}

impl Tab {
    pub fn host(&self) -> Option<BrowserHost> {
        self.browser.as_ref().and_then(|b| b.host())
    }
    pub fn main_frame(&self) -> Option<Frame> {
        self.browser.as_ref().and_then(|b| b.main_frame())
    }
}

/// A permission prompt waiting for the user (shown in the window's UI bar).
pub struct Prompt {
    pub id: u64,
    pub tab: TabId,
    pub origin: String,
    pub permissions: Vec<String>,
    pub reply: permissions::PromptReply,
}

pub struct Win {
    pub id: WinId,
    pub window: Option<Window>,
    pub ui_view: BrowserView,
    pub ui_browser: Option<Browser>,
    pub ui_height: Rc<Cell<i32>>,
    pub ui_ready: bool,
    /// Vertical-tabs sidebar (a second UI view) when enabled.
    pub side_view: Option<BrowserView>,
    pub side_browser: Option<Browser>,
    /// The horizontal box around `content`, when something can stand beside it.
    pub row: Option<Panel>,
    /// The AI agent's panel, made the first time it is opened.
    pub agent: agent::Side,
    /// The address bar's suggestion list.
    pub suggest: suggest::Suggest,
    pub content: Panel,
    /// The tabs, the one shown and the groups of the current workspace.
    pub tabs: Vec<TabId>,
    pub active: Option<TabId>,
    pub groups: Vec<Group>,
    pub workspace: u32,
    pub previous_workspace: u32,
    /// Those of the workspaces not shown.
    pub parked: BTreeMap<u32, Parked>,
    /// The tab to show after a change of workspace.
    pub resume: Option<TabId>,
    /// An open "are you sure?" bar, and whether one is being prepared.
    pub confirm: Option<confirm::Confirm>,
    pub checking: bool,
    /// The window may close without asking its pages.
    pub close_approved: bool,
    pub private: bool,
    /// An AI window, and whose: isolated in-memory context, leaves no traces.
    pub ai: Option<mcp::Who>,
    pub closing: bool,
    pub closed_tabs: ClosedTabs,
    pub html_fullscreen: bool,
    pub prompts: Vec<Prompt>,
    /// Ask the UI to focus the address bar once it is ready.
    pub pending_focus_omnibox: bool,
}

/// A workspace's tabs in a window that shows another one.
#[derive(Default)]
pub struct Parked {
    pub tabs: Vec<TabId>,
    pub active: Option<TabId>,
    pub groups: Vec<Group>,
}

impl Win {
    /// The tabs of all workspaces, those shown first.
    pub fn all_tabs(&self) -> Vec<TabId> {
        self.tabs
            .iter()
            .chain(self.parked.values().flat_map(|p| &p.tabs))
            .copied()
            .collect()
    }

    /// The tabs of a workspace in this window, if it has any.
    pub fn strip(&self, workspace: u32) -> Option<&[TabId]> {
        if workspace == self.workspace {
            Some(&self.tabs)
        } else {
            self.parked.get(&workspace).map(|p| p.tabs.as_slice())
        }
    }

    pub fn groups_of(&self, workspace: u32) -> &[Group] {
        if workspace == self.workspace {
            &self.groups
        } else {
            self.parked
                .get(&workspace)
                .map_or(&[], |p| p.groups.as_slice())
        }
    }

    pub fn groups_mut(&mut self, workspace: u32) -> Option<&mut Vec<Group>> {
        if workspace == self.workspace {
            Some(&mut self.groups)
        } else {
            self.parked.get_mut(&workspace).map(|p| &mut p.groups)
        }
    }

    pub fn group_count(&self) -> usize {
        self.groups.len() + self.parked.values().map(|p| p.groups.len()).sum::<usize>()
    }

    pub fn ui_frame(&self) -> Option<Frame> {
        self.ui_browser.as_ref().and_then(|b| b.main_frame())
    }
}

/// What a CEF browser id refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserRef {
    Tab(TabId),
    Ui(WinId),
    /// The AI agent's panel: may only use the `agent_*` commands.
    Agent(WinId),
    /// The popup of a Chrome extension: may not use the API at all.
    Extension(WinId),
    /// The address bar's suggestion list: may only use `suggest_*`.
    Suggest(WinId),
}

pub struct State {
    pub paths: ProfilePaths,
    pub db: Database,
    /// In-memory database used for private windows' history-like data.
    pub private_db: Database,
    pub settings: Settings,
    pub launch: LaunchOptions,
    pub windows: BTreeMap<WinId, Win>,
    pub tabs: HashMap<TabId, Tab>,
    pub browsers: HashMap<i32, BrowserRef>,
    pub content_client: Client,
    pub ui_client: Client,
    /// Popups of Chrome extensions, and the window that lists them.
    pub extension_client: Client,
    pub manager_client: Client,
    pub extensions: extensions::Extensions,
    pub private_context: Option<RequestContext>,
    /// The list of workspaces, and the contexts of those with own logins.
    pub workspaces: Workspaces,
    pub ws_contexts: HashMap<u32, RequestContext>,
    /// Those of them whose profile is loaded, and tabs waiting for one.
    pub ws_ready: HashSet<u32>,
    pub ws_waiting: Vec<TabId>,
    /// Tabs whose pages are being looked at before they are put to sleep.
    pub sleep_checks: HashSet<TabId>,
    /// Pages that did not answer before their window was closed.
    pub hung_tabs: HashSet<TabId>,
    /// In-memory contexts of the AI windows, one for each AI (not the user's
    /// profile).
    pub ai_contexts: HashMap<mcp::Who, RequestContext>,
    pub downloads: downloads::Downloads,
    /// Windows whose UI needs a state push.
    pub dirty: HashSet<WinId>,
    pub flush_scheduled: bool,
    pub session_save_scheduled: bool,
    /// Set when the last normal window closes, so that the saved session
    /// keeps that window's tabs for the next start.
    pub session_frozen: bool,
    pub last_window_focus: Option<WinId>,
    /// Live CEF browsers (tabs + UI); the app quits when this and the
    /// window list are both empty.
    pub live_browsers: usize,
    /// Proton Pass login cache (no passwords).
    pub passwords: passwords::Store,
    pub zoom: zoom::Zoom,
    /// Reader view's look as chosen in a private window (never saved).
    pub private_reader: Option<ferrite_core::reader::Prefs>,
    /// Paired devices (see `sync.rs`).
    pub sync: sync::Devices,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static PRELOAD: RefCell<Option<(ProfilePaths, Settings, LaunchOptions)>> = const { RefCell::new(None) };
}

/// Run `f` with the state. Returns `None` (and logs) if the state is not
/// initialised or already borrowed further up the stack.
pub fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().map(f),
        Err(_) => {
            tracing::error!("browser state re-entered; dropping call");
            None
        }
    })
}

/// Run `f` with the state on a fresh UI-thread stack.
pub fn later(f: impl FnOnce(&mut State) + 'static) {
    engine::post_local(move || {
        with_state(f);
    });
}

/// Called in `main` before CEF initialises.
pub fn preload(paths: ProfilePaths, settings: Settings, launch: LaunchOptions) {
    PRELOAD.with(|p| *p.borrow_mut() = Some((paths, settings, launch)));
}

/// `LANGUAGE` as Ferrite was started with it, if [`set_language`] changed it.
static STARTED_WITH: OnceLock<Option<OsString>> = OnceLock::new();

/// Make Chromium use `language`. Only from `main`, before any thread starts.
pub fn set_language(language: &str) {
    let _ = STARTED_WITH.set(std::env::var_os("LANGUAGE"));
    std::env::set_var("LANGUAGE", language);
}

/// Other programs that Ferrite starts get the user's own `LANGUAGE` back.
pub fn restore_language(command: &mut std::process::Command) {
    match STARTED_WITH.get() {
        Some(Some(language)) => command.env("LANGUAGE", language),
        Some(None) => command.env_remove("LANGUAGE"),
        None => command,
    };
}

/// Chromium switches derived from settings, applied to the browser process.
pub fn chromium_switches(settings: &Settings) -> Vec<(String, Option<String>)> {
    use ferrite_core::settings::Theme;
    let mut switches = Vec::new();
    if settings.theme == Theme::Dark {
        // Web content sees `prefers-color-scheme: dark`, Chromium UI is dark.
        switches.push(("force-dark-mode".to_string(), None));
    }
    if settings.send_do_not_track {
        // Handled per request in the resource request handler; nothing here.
    }
    switches
}

/// Called from `on_context_initialized` on the UI thread.
pub fn start() {
    let Some((paths, settings, launch)) = PRELOAD.with(|p| p.borrow_mut().take()) else {
        tracing::error!("browser::start called without preload");
        return;
    };
    let db = match Database::open(&paths.database) {
        Ok(db) => db,
        Err(err) => {
            tracing::error!("cannot open profile database ({err:#}); using a temporary one");
            match Database::open_in_memory() {
                Ok(db) => db,
                Err(err) => {
                    tracing::error!("cannot open a temporary database either: {err:#}");
                    return;
                }
            }
        }
    };
    let private_db = match Database::open_in_memory() {
        Ok(db) => db,
        Err(err) => {
            tracing::error!("cannot open the private-mode database: {err:#}");
            return;
        }
    };

    scheme::register(None);

    let mut workspaces = Workspaces::load(&paths.workspaces);
    // Folders of deleted workspaces: nothing has opened them in this run.
    if workspaces.remove_data(&paths.cef_cache) {
        if let Err(err) = workspaces.save(&paths.workspaces) {
            tracing::warn!("saving workspaces failed: {err:#}");
        }
    }
    workspaces::COUNT.store(workspaces.list.len(), std::sync::atomic::Ordering::Relaxed);

    let state = State {
        paths,
        db,
        private_db,
        settings,
        launch: launch.clone(),
        windows: BTreeMap::new(),
        tabs: HashMap::new(),
        browsers: HashMap::new(),
        content_client: handlers::make_client(handlers::ClientKind::Content),
        ui_client: handlers::make_client(handlers::ClientKind::Ui),
        extension_client: handlers::make_client(handlers::ClientKind::Extension),
        manager_client: handlers::make_client(handlers::ClientKind::Manager),
        extensions: extensions::Extensions::default(),
        private_context: None,
        workspaces,
        ws_contexts: HashMap::new(),
        ws_ready: HashSet::new(),
        ws_waiting: Vec::new(),
        sleep_checks: HashSet::new(),
        hung_tabs: HashSet::new(),
        ai_contexts: HashMap::new(),
        downloads: downloads::Downloads::default(),
        dirty: HashSet::new(),
        flush_scheduled: false,
        session_save_scheduled: false,
        session_frozen: false,
        last_window_focus: None,
        live_browsers: 0,
        passwords: passwords::Store::default(),
        zoom: zoom::Zoom::default(),
        private_reader: None,
        sync: sync::Devices::default(),
    };
    STATE.with(|cell| *cell.borrow_mut() = Some(state));

    if let Some(list) = with_state(|s| s.settings.adblock_exceptions.clone()) {
        handlers::set_exceptions(list);
    }
    handlers::SEND_DNT.store(state_dnt(), std::sync::atomic::Ordering::Relaxed);
    if with_state(|s| s.settings.adblock_enabled).unwrap_or(false) {
        handlers::ADBLOCK.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(dir) = with_state(|s| s.paths.filter_lists.clone()) {
            handlers::start_blocker(dir);
        }
    }
    schedule_housekeeping();
    with_state(|s| {
        updates::init(s);
        passwords::apply_capture_flag(s);
        if s.settings.proton_pass {
            passwords::tick(s);
        }
        theme::apply_to_context(s, None);
        spellcheck::apply(s, None);
        zoom::start(s);
        reader::publish(s);
        session::restore_or_open(s, &launch);
        mcp::apply_settings(s);
        extensions::start(s);
        sync::start(s);
    });
}

fn state_dnt() -> bool {
    with_state(|s| s.settings.send_do_not_track).unwrap_or(false)
}

/// Periodic work: tab sleeping, password cache, update check.
fn schedule_housekeeping() {
    engine::post_local_delayed(60_000, || {
        with_state(tabs::sleep_idle_tabs);
        with_state(passwords::tick);
        with_state(updates::tick);
        schedule_housekeeping();
    });
}

/// Another `ferrite` process was started for this profile.
pub fn relaunch(urls: Vec<String>, private: bool) {
    later(move |s| {
        let urls: Vec<String> = urls.iter().map(|u| s.resolve_input(u)).collect();
        if private {
            window::open_window(s, window::WindowInit::private(urls));
            return;
        }
        let target = s
            .last_window_focus
            .filter(|w| {
                s.windows
                    .get(w)
                    .is_some_and(|w| !w.private && w.ai.is_none() && !w.closing)
            })
            .or_else(|| {
                s.windows
                    .values()
                    .find(|w| !w.private && w.ai.is_none() && !w.closing)
                    .map(|w| w.id)
            });
        match (target, urls.is_empty()) {
            (Some(win), false) => {
                for url in urls {
                    tabs::new_tab(s, win, &url, tabs::NewTab::foreground());
                }
                s.focus_window(win);
            }
            (Some(win), true) => {
                window::open_window(s, window::WindowInit::normal(vec![]));
                let _ = win;
            }
            (None, _) => {
                window::open_window(s, window::WindowInit::normal(urls));
            }
        }
    });
}

/// Called after the message loop ends, before `shutdown()`.
pub fn before_shutdown() {
    mcp::shutdown();
    sync::shutdown();
    with_state(|s| {
        s.downloads.cancel_all();
        session::mark_clean_exit(s);
        workspaces::shutdown(s);
    });
}

impl State {
    pub fn resolve_input(&self, input: &str) -> String {
        let template = ferrite_core::search::engine_template(&self.settings);
        ferrite_core::omnibox::resolve_input(input, &template)
    }

    /// The database for the window: private and AI windows never touch disk.
    pub fn db_for(&self, win: WinId) -> &Database {
        if self.is_ephemeral(win) {
            &self.private_db
        } else {
            &self.db
        }
    }

    pub fn is_private(&self, win: WinId) -> bool {
        self.windows.get(&win).is_some_and(|w| w.private)
    }

    /// Private or AI window: nothing about it is written to the profile.
    pub fn is_ephemeral(&self, win: WinId) -> bool {
        self.windows
            .get(&win)
            .is_some_and(|w| w.private || w.ai.is_some())
    }

    /// The AI control state of a tab (None for unknown tabs).
    /// Whose own tab this is, if it is one an AI opened.
    pub fn ai_owner(&self, tab: TabId) -> Option<mcp::Who> {
        self.tabs
            .get(&tab)
            .filter(|t| t.ai == ferrite_mcp::policy::Control::Own)
            .map(|t| t.ai_who)
    }

    pub fn ai_control(&self, tab: TabId) -> ferrite_mcp::policy::Control {
        self.tabs.get(&tab).map(|t| t.ai).unwrap_or_default()
    }

    pub fn tab_of_browser(&self, browser_id: i32) -> Option<TabId> {
        match self.browsers.get(&browser_id) {
            Some(BrowserRef::Tab(t)) => Some(*t),
            _ => None,
        }
    }

    /// Window for any browser: a tab's window or the window whose UI it is.
    pub fn win_of_browser(&self, browser_id: i32) -> Option<WinId> {
        match self.browsers.get(&browser_id)? {
            BrowserRef::Tab(t) => self.tabs.get(t).map(|t| t.win),
            BrowserRef::Ui(w)
            | BrowserRef::Agent(w)
            | BrowserRef::Extension(w)
            | BrowserRef::Suggest(w) => Some(*w),
        }
    }

    pub fn active_tab(&self, win: WinId) -> Option<TabId> {
        self.windows.get(&win).and_then(|w| w.active)
    }

    pub fn focus_window(&mut self, win: WinId) {
        if let Some(window) = self.windows.get(&win).and_then(|w| w.window.clone()) {
            window.show();
            window.activate();
        }
    }

    /// Queue a UI state push for `win`.
    pub fn mark_dirty(&mut self, win: WinId) {
        self.dirty.insert(win);
        if !self.flush_scheduled {
            self.flush_scheduled = true;
            later(|s| {
                s.flush_scheduled = false;
                s.flush_ui();
            });
        }
    }

    pub fn mark_all_dirty(&mut self) {
        let ids: Vec<WinId> = self.windows.keys().copied().collect();
        for id in ids {
            self.mark_dirty(id);
        }
        // Bookmarks are among what changes in all windows.
        sync::changed(self);
    }

    fn flush_ui(&mut self) {
        let dirty: Vec<WinId> = self.dirty.drain().collect();
        for win in dirty {
            agent::push_context(self, win);
            let Some(w) = self.windows.get(&win) else {
                continue;
            };
            if !w.ui_ready {
                continue;
            }
            let snapshot = api::window_snapshot(self, win);
            self.ui_call(win, "onState", &snapshot);
            extension_hub::draw(self, win);
        }
        extension_hub::host(self);
        extension_hub::tell_tabs(self);
        sync::tabs_changed(self);
    }

    /// Call `window.ferrite.<method>(arg)` in the window's UI page.
    pub fn ui_call(&self, win: WinId, method: &str, arg: &serde_json::Value) {
        let Some(frame) = self.windows.get(&win).and_then(|w| w.ui_frame()) else {
            return;
        };
        // JSON is a valid JavaScript expression; method names are ours.
        let code = format!("window.ferrite && window.ferrite.{method}({arg});");
        frame.execute_java_script(Some(&cef_str(&code)), Some(&cef_str("")), 0);
        if let Some(side) = self
            .windows
            .get(&win)
            .and_then(|w| w.side_browser.as_ref())
            .and_then(|b| b.main_frame())
        {
            side.execute_java_script(Some(&cef_str(&code)), Some(&cef_str("")), 0);
        }
    }

    pub fn schedule_session_save(&mut self) {
        if self.session_save_scheduled {
            return;
        }
        self.session_save_scheduled = true;
        engine::post_local_delayed(1000, || {
            with_state(|s| {
                s.session_save_scheduled = false;
                session::save(s, false);
                sync::tabs_changed(s);
            });
        });
    }

    pub fn save_settings(&mut self) {
        if let Err(err) = self.settings.save(&self.paths.settings) {
            tracing::warn!("saving settings failed: {err:#}");
        }
        sync::settings_changed(self);
    }

    /// Request context for new browsers (None = global/profile).
    /// With the AI window's own in-memory context when `ai` (never shared
    /// with private windows).
    pub fn context_for_kind(
        &mut self,
        private: bool,
        ai: Option<mcp::Who>,
    ) -> Option<RequestContext> {
        if let (Some(who), false) = (ai, private) {
            if !self.ai_contexts.contains_key(&who) {
                let settings = RequestContextSettings {
                    persist_session_cookies: 0,
                    ..Default::default()
                };
                let ctx = request_context_create_context(Some(&settings), None);
                if let Some(ctx) = &ctx {
                    scheme::register(Some(ctx));
                    theme::apply_to_context(self, Some(ctx));
                    spellcheck::apply(self, Some(ctx));
                }
                self.ai_contexts.extend(ctx.map(|ctx| (who, ctx)));
            }
            return self.ai_contexts.get(&who).cloned();
        }
        if !private {
            return None;
        }
        if self.private_context.is_none() {
            // Empty cache path = in-memory: cookies, storage and cache vanish
            // when the last private browser closes.
            let settings = RequestContextSettings {
                persist_session_cookies: 0,
                ..Default::default()
            };
            let ctx = request_context_create_context(Some(&settings), None);
            if let Some(ctx) = &ctx {
                scheme::register(Some(ctx));
                theme::apply_to_context(self, Some(ctx));
                spellcheck::apply(self, Some(ctx));
            }
            self.private_context = ctx;
        }
        self.private_context.clone()
    }

    pub fn browser_closed(&mut self) {
        self.live_browsers = self.live_browsers.saturating_sub(1);
        self.maybe_quit();
    }

    pub fn maybe_quit(&mut self) {
        if self.windows.is_empty() && self.live_browsers == 0 {
            tracing::info!("all windows closed; quitting");
            quit_message_loop();
        }
    }
}
