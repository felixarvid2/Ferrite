//! Top-level browser windows built with CEF Views:
//!
//! ```text
//! Window (vertical BoxLayout)
//! ├── UI BrowserView   ferrite://app/chrome.html  (tabs, toolbar, bars)
//! └── content Panel    (FillLayout; one BrowserView per tab, only the
//!                       active one visible)
//! ```
//!
//! With vertical tabs or the AI agent the content sits in a horizontal box:
//! `[tab sidebar | content | agent panel]`.

use super::{
    agent, later, next_id, suggest, tabs, theme, with_state, BrowserRef, State, TabId, Win, WinId,
};
use crate::engine::{self, cef_str};
use cef::*;
use ferrite_core::closed_tabs::ClosedTabs;
use ferrite_core::i18n::tr;
use ferrite_core::tab_groups::Group;
use ferrite_core::workspaces::DEFAULT_ID;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

/// Width (px) of the resize frame around frameless windows.
const RESIZE_BORDER: i32 = 4;

pub const UI_URL: &str = "ferrite://app/chrome.html";
/// The same UI page in sidebar (vertical tabs) mode.
pub const SIDE_URL: &str = "ferrite://app/chrome.html#side";
/// The AI agent's panel.
pub const AGENT_URL: &str = "ferrite://app/agent.html";
/// Width of the vertical-tabs sidebar.
const SIDE_WIDTH: i32 = 240;
/// Width of the AI agent's panel.
const AGENT_WIDTH: i32 = 380;
/// Height of the UI strip before the page reports its real height.
const INITIAL_UI_HEIGHT: i32 = 78;

pub struct TabInit {
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub group: Option<u32>,
}

/// What a restored window has in a workspace it does not show.
pub struct ParkedInit {
    pub workspace: u32,
    pub tabs: Vec<TabInit>,
    pub active: usize,
    pub groups: Vec<Group>,
}

pub struct WindowInit {
    pub private: bool,
    /// The AI window (isolated context, marked), see `mcp.rs`.
    pub ai: Option<super::mcp::Who>,
    pub tabs: Vec<TabInit>,
    pub active: usize,
    pub bounds: Option<Rect>,
    pub maximized: bool,
    /// The workspace of `tabs`, its groups, and the other workspaces.
    pub workspace: u32,
    pub groups: Vec<Group>,
    pub parked: Vec<ParkedInit>,
}

/// The workspace a window opened from this tab is to show.
pub fn workspace_of(s: &State, tab: Option<TabId>) -> u32 {
    tab.and_then(|t| s.tabs.get(&t))
        .map_or(DEFAULT_ID, |t| t.workspace)
}

impl WindowInit {
    fn with_urls(private: bool, urls: Vec<String>) -> Self {
        let urls = if urls.is_empty() {
            vec![super::NEW_TAB_URL.to_string()]
        } else {
            urls
        };
        WindowInit {
            private,
            ai: None,
            tabs: urls
                .into_iter()
                .map(|url| TabInit {
                    url,
                    title: String::new(),
                    pinned: false,
                    group: None,
                })
                .collect(),
            active: 0,
            bounds: None,
            maximized: false,
            workspace: DEFAULT_ID,
            groups: Vec::new(),
            parked: Vec::new(),
        }
    }
    pub fn normal(urls: Vec<String>) -> Self {
        Self::with_urls(false, urls)
    }
    pub fn private(urls: Vec<String>) -> Self {
        Self::with_urls(true, urls)
    }
}

pub fn browser_settings(s: &State) -> BrowserSettings {
    BrowserSettings {
        background_color: theme::window_background(&s.settings),
        ..Default::default()
    }
}

pub fn open_window(s: &mut State, init: WindowInit) -> Option<WinId> {
    let id = next_id();
    let height = Rc::new(Cell::new(INITIAL_UI_HEIGHT));
    let mut ctx = s.context_for_kind(init.private, init.ai);
    let settings = browser_settings(s);

    let mut ui_client = s.ui_client.clone();
    let mut ui_delegate = UiViewDelegate::new(id, height.clone(), Role::Strip);
    let Some(ui_view) = browser_view_create(
        Some(&mut ui_client),
        Some(&cef_str(UI_URL)),
        Some(&settings),
        None,
        ctx.as_mut(),
        Some(&mut ui_delegate),
    ) else {
        tracing::error!("could not create the UI browser view");
        return None;
    };
    ui_view.set_background_color(theme::window_background(&s.settings));

    let Some(content) = panel_create(None) else {
        tracing::error!("could not create the content panel");
        return None;
    };
    content.set_to_fill_layout();
    content.set_background_color(theme::window_background(&s.settings));

    // [tab sidebar | content | agent panel] in a horizontal box below the toolbar.
    let mut side_view = None;
    let mut row = None;
    if s.settings.vertical_tabs || agent::offered(init.private, init.ai.is_some()) {
        row = panel_create(None);
    }
    let layout = row.as_ref().and_then(|row| {
        row.set_to_box_layout(Some(&BoxLayoutSettings {
            horizontal: 1,
            cross_axis_alignment: AxisAlignment::STRETCH,
            ..Default::default()
        }))
    });
    if let (true, Some(row)) = (s.settings.vertical_tabs, &row) {
        let mut side_client = s.ui_client.clone();
        let mut side_delegate = UiViewDelegate::new(id, Rc::new(Cell::new(0)), Role::Side);
        let side = browser_view_create(
            Some(&mut side_client),
            Some(&cef_str(SIDE_URL)),
            Some(&settings),
            None,
            ctx.as_mut(),
            Some(&mut side_delegate),
        );
        if let Some(side) = side {
            side.set_background_color(theme::frame_color(
                &s.settings,
                init.private,
                init.ai.is_some(),
            ));
            row.add_child_view(Some(&mut View::from(&side)));
            side_view = Some(side);
        }
    }
    if let Some(row) = &row {
        let mut cv = View::from(&content);
        row.add_child_view(Some(&mut cv));
        if let Some(layout) = layout {
            layout.set_flex_for_view(Some(&mut cv), 1);
        }
    }
    let body = row.clone().unwrap_or_else(|| content.clone());
    let workspace = if super::workspaces::offered(init.private, init.ai.is_some())
        && s.workspaces.get(init.workspace).is_some()
    {
        init.workspace
    } else {
        DEFAULT_ID
    };

    s.windows.insert(
        id,
        Win {
            id,
            window: None,
            ui_view: ui_view.clone(),
            ui_browser: None,
            ui_height: height,
            ui_ready: false,
            side_view,
            side_browser: None,
            row,
            agent: agent::Side::default(),
            suggest: suggest::Suggest::default(),
            content: content.clone(),
            tabs: Vec::new(),
            active: None,
            groups: Vec::new(),
            workspace,
            previous_workspace: DEFAULT_ID,
            parked: BTreeMap::new(),
            resume: None,
            confirm: None,
            checking: false,
            close_approved: false,
            private: init.private,
            ai: init.ai,
            closing: false,
            closed_tabs: ClosedTabs::new(),
            html_fullscreen: false,
            prompts: Vec::new(),
            pending_focus_omnibox: false,
        },
    );

    // Groups get new ids: saved ones may clash with those handed out now.
    let mut shown = Vec::new();
    let ids = adopt_groups(s, id, workspace, init.groups, &mut shown);
    // (Popup windows start empty and adopt the popup's view right after.)
    let active = init.active.min(init.tabs.len().saturating_sub(1));
    let mut active_id = None;
    for (i, t) in init.tabs.into_iter().enumerate() {
        let opts = tabs::NewTab {
            background: true,
            lazy: i != active,
            pinned: t.pinned,
            title: t.title,
            group: t.group.and_then(|g| ids.get(&g).copied()),
            workspace: Some(workspace),
            ..Default::default()
        };
        let tab = tabs::new_tab(s, id, &t.url, opts);
        if i == active {
            active_id = tab;
        }
    }
    for parked in init.parked {
        let ws = parked.workspace;
        if ws == workspace || s.workspaces.get(ws).is_none() || parked.tabs.is_empty() {
            continue;
        }
        if let Some(w) = s.windows.get_mut(&id) {
            w.parked.entry(ws).or_default();
        }
        let mut groups = Vec::new();
        let ids = adopt_groups(s, id, ws, parked.groups, &mut groups);
        let mut last = None;
        for (i, t) in parked.tabs.into_iter().enumerate() {
            let opts = tabs::NewTab {
                background: true,
                lazy: true,
                pinned: t.pinned,
                title: t.title,
                group: t.group.and_then(|g| ids.get(&g).copied()),
                workspace: Some(ws),
                ..Default::default()
            };
            let tab = tabs::new_tab(s, id, &t.url, opts);
            if i == parked.active {
                last = tab;
            }
        }
        if let Some(p) = s.windows.get_mut(&id).and_then(|w| w.parked.get_mut(&ws)) {
            p.active = last;
        }
    }
    if let Some(tab) = active_id {
        tabs::activate(s, id, tab);
    }

    let mut delegate = MainWindowDelegate::new(
        id,
        ui_view,
        body,
        init.bounds.unwrap_or(Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        }),
        init.maximized,
        window_name(init.private, init.ai.is_some()),
        (!s.settings.system_titlebar)
            .then(|| theme::frame_color(&s.settings, init.private, init.ai.is_some())),
    );
    install_linux_window_properties(&mut delegate);
    let window = window_create_top_level(Some(&mut delegate));
    if let Some(w) = s.windows.get_mut(&id) {
        w.window = window;
    }
    s.last_window_focus = Some(id);
    if init.private || init.ai.is_some() {
        super::zoom::watch(s);
    }
    s.schedule_session_save();
    Some(id)
}

/// Give a restored workspace its groups; returns saved id -> new id.
fn adopt_groups(
    s: &mut State,
    win: WinId,
    workspace: u32,
    saved: Vec<Group>,
    groups: &mut Vec<Group>,
) -> HashMap<u32, u32> {
    let mut ids = HashMap::new();
    if !super::workspaces::here(s, win) {
        return ids;
    }
    for mut group in saved {
        let id = next_id();
        ids.insert(group.id, id);
        group.id = id;
        groups.push(group);
    }
    if let Some(list) = s
        .windows
        .get_mut(&win)
        .and_then(|w| w.groups_mut(workspace))
    {
        list.append(groups);
    }
    ids
}

/// Close a window (the user asked, or its last tab is gone). Pages with
/// unsaved work are asked first, see `confirm`.
pub fn close_window(s: &mut State, win: WinId) {
    if s.windows.get(&win).is_some_and(|w| w.all_tabs().is_empty()) {
        approve_close(s, win);
    } else {
        super::confirm::close_window(s, win);
    }
}

/// Close it now.
pub fn approve_close(s: &mut State, win: WinId) {
    if let Some(w) = s.windows.get_mut(&win) {
        w.close_approved = true;
    }
    prepare_close(s, win);
    // (Posted before the window's close, so they run first.)
    super::confirm::end_hung(s, win);
    if let Some(window) = s.windows.get(&win).and_then(|w| w.window.clone()) {
        engine::post_local(move || window.close());
    }
}

/// Close everything (any unsaved work has been asked about).
pub fn quit(s: &mut State) {
    let ids: Vec<WinId> = s.windows.keys().copied().collect();
    // Keep every normal window in the session, not just the last.
    super::session::save(s, true);
    s.session_frozen = true;
    for id in ids {
        approve_close(s, id);
    }
}

/// The window manager asks to close: yes, or first ask the pages.
fn may_close(s: &mut State, win: WinId) -> bool {
    let Some(w) = s.windows.get(&win) else {
        return true;
    };
    if w.closing || w.close_approved {
        prepare_close(s, win);
        return true;
    }
    later(move |s| close_window(s, win));
    false
}

/// Runs before a window goes away: keeps the session if it is the last
/// normal window, so the next start can restore it.
fn prepare_close(s: &mut State, win: WinId) {
    let Some(w) = s.windows.get(&win) else { return };
    if w.closing {
        return;
    }
    let private = w.private || w.ai.is_some();
    let others = s
        .windows
        .values()
        .filter(|o| o.id != win && !o.private && o.ai.is_none() && !o.closing)
        .count();
    if !private && others == 0 && !s.session_frozen {
        super::session::save(s, true);
        s.session_frozen = true;
    }
    if let Some(w) = s.windows.get_mut(&win) {
        w.closing = true;
    }
    s.schedule_session_save();
}

fn window_destroyed(s: &mut State, win: WinId) {
    let Some(w) = s.windows.remove(&win) else {
        return;
    };
    for tab in w.all_tabs() {
        s.sleep_checks.remove(&tab);
        super::reader::forget(tab);
        if let Some(t) = s.tabs.remove(&tab) {
            if let Some(b) = &t.browser {
                // The browser closes with the view hierarchy; keep the id
                // mapped to nothing so late callbacks are ignored.
                s.browsers.remove(&b.identifier());
            }
        }
    }
    if let Some(b) = &w.ui_browser {
        s.browsers.remove(&b.identifier());
    }
    if let Some(b) = &w.suggest.browser {
        s.browsers.remove(&b.identifier());
    }
    let windows = &s.windows;
    s.ai_contexts
        .retain(|who, _| windows.values().any(|w| w.ai == Some(*who)));
    // The conversation in its panel ended with it.
    super::drive::end(s, win);
    super::extensions::window_gone(s, win);
    super::zoom::window_gone(s);
    if !s.windows.values().any(|w| w.private) {
        s.private_context = None;
        s.private_reader = None;
    }
    if !s.windows.values().any(|w| w.private || w.ai.is_some()) {
        // Forget private browsing traces kept in memory.
        if let Ok(db) = ferrite_core::db::Database::open_in_memory() {
            s.private_db = db;
        }
    }
    if s.last_window_focus == Some(win) {
        s.last_window_focus = s.windows.keys().next().copied();
    }
    s.schedule_session_save();
    s.maybe_quit();
}

/// Update the native window title from the active tab.
pub fn update_title(s: &State, win: WinId) {
    let Some(w) = s.windows.get(&win) else { return };
    let title = w
        .active
        .and_then(|t| s.tabs.get(&t))
        .map(|t| {
            if t.title.is_empty() {
                t.url.clone()
            } else {
                t.title.clone()
            }
        })
        .unwrap_or_default();
    let suffix = window_name(w.private, w.ai.is_some());
    let full = if title.is_empty() {
        suffix.to_string()
    } else {
        format!("{title} — {suffix}")
    };
    if let Some(window) = &w.window {
        window.set_title(Some(&cef_str(&full)));
    }
}

/// Resize the UI strip (the page reports its content height).
pub fn set_ui_height(s: &mut State, win: WinId, height: i32) {
    let Some(w) = s.windows.get(&win) else { return };
    let height = height.clamp(30, 2000);
    if w.ui_height.get() == height {
        return;
    }
    w.ui_height.set(height);
    w.ui_view.invalidate_layout();
    if let Some(window) = &w.window {
        window.layout();
    }
}

/// Hide the UI strip while a page is in HTML fullscreen (video etc.).
pub fn set_html_fullscreen(s: &mut State, win: WinId, fullscreen: bool) {
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    w.html_fullscreen = fullscreen;
    suggest::dismiss(s, win);
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    w.ui_view.set_visible(!fullscreen as i32);
    if let Some(side) = &w.side_view {
        side.set_visible(!fullscreen as i32);
    }
    if let Some(view) = &w.agent.view {
        view.set_visible((w.agent.open && !fullscreen) as i32);
    }
    if let Some(window) = &w.window {
        if window.is_fullscreen() != fullscreen as i32 {
            window.set_fullscreen(fullscreen as i32);
        }
        window.layout();
    }
}

/// Show or hide the AI agent's panel to the right of the page.
pub fn show_agent(s: &mut State, win: WinId, open: bool) {
    let Some(w) = s.windows.get(&win) else { return };
    let Some(row) = w.row.clone() else { return };
    if open && w.agent.view.is_none() {
        let mut client = s.ui_client.clone();
        let mut delegate = UiViewDelegate::new(win, Rc::new(Cell::new(0)), Role::Agent);
        let view = browser_view_create(
            Some(&mut client),
            Some(&cef_str(AGENT_URL)),
            Some(&browser_settings(s)),
            None,
            None,
            Some(&mut delegate),
        );
        let Some(view) = view else {
            tracing::error!("could not create the agent's panel");
            return;
        };
        view.set_background_color(theme::window_background(&s.settings));
        row.add_child_view(Some(&mut View::from(&view)));
        if let Some(w) = s.windows.get_mut(&win) {
            w.agent.view = Some(view);
        }
    }
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    w.agent.open = open;
    if let Some(view) = &w.agent.view {
        view.set_visible((open && !w.html_fullscreen) as i32);
    }
    row.invalidate_layout();
    if let Some(window) = &w.window {
        window.layout();
    }
    s.mark_dirty(win);
}

/// Bring a window to the front.
pub fn raise(s: &mut State, win: WinId) {
    if let Some(window) = s.windows.get(&win).and_then(|w| w.window.clone()) {
        window.activate();
        window.bring_to_top();
    }
}

pub fn toggle_fullscreen(s: &mut State, win: WinId) {
    if let Some(window) = s.windows.get(&win).and_then(|w| w.window.clone()) {
        let fs = window.is_fullscreen() == 0;
        window.set_fullscreen(fs as i32);
    }
}

wrap_window_delegate! {
    struct MainWindowDelegate {
        win_id: WinId,
        ui_view: BrowserView,
        content: Panel,
        bounds: Rect,
        maximized: bool,
        title: &'static str,
        // Some(frame colour) for a frameless window.
        frameless: Option<u32>,
    }

    impl ViewDelegate {
        fn minimum_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 480, height: 320 }
        }
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size { width: 1280, height: 860 }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            let layout = window.set_to_box_layout(Some(&BoxLayoutSettings {
                horizontal: 0,
                cross_axis_alignment: AxisAlignment::STRETCH,
                ..Default::default()
            }));
            let mut ui = View::from(&self.ui_view);
            let mut content = View::from(&self.content);
            window.add_child_view(Some(&mut ui));
            window.add_child_view(Some(&mut content));
            if let Some(layout) = layout {
                layout.set_flex_for_view(Some(&mut content), 1);
            }
            let title = self.title;
            window.set_title(Some(&cef_str(title)));
            if let Some(frame_color) = self.frameless {
                // Web content is a native child window that swallows mouse
                // events, so leave a thin frame for resizing from the edges.
                window.set_insets(Some(&Insets { top: 0, left: RESIZE_BORDER, bottom: RESIZE_BORDER, right: RESIZE_BORDER }));
                window.set_background_color(frame_color);
            }
            window.show();
            set_wm_class(window);
            if self.maximized {
                window.maximize();
            }
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            let win = self.win_id;
            later(move |s| window_destroyed(s, win));
        }

        fn can_close(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            // When we close the window ourselves the state is borrowed and
            // the preparation already happened.
            let win = self.win_id;
            with_state(|s| may_close(s, win)).unwrap_or(true) as ::std::os::raw::c_int
        }

        fn initial_bounds(&self, _window: Option<&mut Window>) -> Rect {
            if self.bounds.width >= 200 && self.bounds.height >= 200 {
                self.bounds.clone()
            } else {
                Rect { x: 0, y: 0, width: 0, height: 0 }
            }
        }

        fn on_window_activation_changed(&self, _window: Option<&mut Window>, active: ::std::os::raw::c_int) {
            if active != 0 {
                let win = self.win_id;
                later(move |s| {
                    s.last_window_focus = Some(win);
                    s.mark_dirty(win);
                });
            }
        }

        fn on_window_bounds_changed(&self, window: Option<&mut Window>, _bounds: Option<&Rect>) {
            // The resize frame is only useful for a normal (restored) window.
            if let (Some(_), Some(window)) = (self.frameless, window) {
                let edge = window.is_maximized() == 0 && window.is_fullscreen() == 0;
                let border = if edge { RESIZE_BORDER } else { 0 };
                if window.insets().left != border {
                    window.set_insets(Some(&Insets { top: 0, left: border, bottom: border, right: border }));
                    window.layout();
                }
            }
            let win = self.win_id;
            later(move |s| {
                super::extensions::window_changed(s, win);
                suggest::dismiss(s, win);
                s.schedule_session_save();
            });
        }

        // cef-rs defaults these to 0 (CEF's C++ defaults are true): without
        // them the window cannot be resized, maximized or minimized.
        fn can_resize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn is_frameless(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            // The tab strip doubles as the title bar (drag regions come from
            // the UI page's `app-region: drag` CSS).
            self.frameless.is_some() as i32
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

/// Which of Ferrite's own pages a view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Tabs, toolbar and bars at the top.
    Strip,
    /// The vertical tabs.
    Side,
    /// The AI agent's panel.
    Agent,
    /// The address bar's suggestion list, over the page.
    Suggest,
}

impl Role {
    fn width(self) -> i32 {
        match self {
            Role::Strip | Role::Suggest => 0,
            Role::Side => SIDE_WIDTH,
            Role::Agent => AGENT_WIDTH,
        }
    }
}

wrap_browser_view_delegate! {
    pub struct UiViewDelegate {
        win_id: WinId,
        height: Rc<Cell<i32>>,
        role: Role,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            if matches!(self.role, Role::Side | Role::Agent) {
                return Size { width: self.role.width(), height: 100 };
            }
            Size { width: 800, height: self.height.get() }
        }
        fn minimum_size(&self, _view: Option<&mut View>) -> Size {
            if self.role == Role::Suggest {
                return Size { width: 100, height: 20 };
            }
            if self.role != Role::Strip {
                return Size { width: self.role.width(), height: 50 };
            }
            Size { width: 200, height: self.height.get() }
        }
    }

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let Some(browser) = browser.cloned() else { return };
            let (win, role) = (self.win_id, self.role);
            later(move |s| {
                if role == Role::Suggest {
                    return suggest::created(s, win, browser);
                }
                let known = if role == Role::Agent { BrowserRef::Agent(win) } else { BrowserRef::Ui(win) };
                s.browsers.insert(browser.identifier(), known);
                if let Some(w) = s.windows.get_mut(&win) {
                    match role {
                        Role::Strip => w.ui_browser = Some(browser),
                        Role::Side => w.side_browser = Some(browser),
                        Role::Agent => w.agent.browser = Some(browser),
                        Role::Suggest => {}
                    }
                }
                super::extension_hub::host(s);
            });
        }

        fn on_popup_browser_view_created(
            &self,
            _view: Option<&mut BrowserView>,
            _popup: Option<&mut BrowserView>,
            _is_devtools: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            0
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

/// Window buttons drawn by the UI strip in frameless mode.
pub fn window_action(s: &mut State, win: WinId, action: &str) {
    let Some(window) = s.windows.get(&win).and_then(|w| w.window.clone()) else {
        return;
    };
    match action {
        "minimize" => window.minimize(),
        "maximize" => {
            if window.is_maximized() != 0 {
                window.restore();
            } else {
                window.maximize();
            }
            s.mark_dirty(win);
        }
        "close" => close_window(s, win),
        _ => {}
    }
}

/// Desktop identity of Ferrite windows: the Wayland app_id must equal the
/// desktop file name (ferrite.desktop) and the X11 WM_CLASS its
/// StartupWMClass, or docks show a generic icon instead of Ferrite's.
const APP_ID: &str = ferrite_mcp::edition::APP_ID;
const WM_CLASS_CLASS: &str = ferrite_mcp::edition::WM_CLASS;

/// Native window title (also the title-bar suffix after the page title).
fn window_name(private: bool, ai: bool) -> &'static str {
    match (ferrite_mcp::edition::MCP_EDITION, private, ai) {
        (false, true, _) => tr("Ferrite (Private)"),
        (false, _, true) => tr("Ferrite (AI)"),
        (true, true, _) => tr("Ferrite-mcp (Private)"),
        (true, _, true) => tr("Ferrite-mcp (AI)"),
        _ => ferrite_mcp::edition::APP_NAME,
    }
}

/// Make CEF ask us for the window's Linux properties through a C callback
/// that writes the strings straight into CEF's struct. (cef-rs's wrapper for
/// `get_linux_window_properties` drops owned strings written into the
/// out-parameter, so its safe version always yields empty values.)
pub(super) fn install_linux_window_properties(delegate: &mut WindowDelegate) {
    let raw = ImplWindowDelegate::get_raw(delegate);
    if raw.is_null() {
        return;
    }
    // SAFETY: `raw` is the live C struct of `delegate`; we only replace one
    // function pointer before CEF sees the delegate.
    unsafe {
        (*raw).get_linux_window_properties = Some(linux_window_properties_c);
    }
}

extern "C" fn linux_window_properties_c(
    _self: *mut sys::_cef_window_delegate_t,
    _window: *mut sys::_cef_window_t,
    properties: *mut sys::_cef_linux_window_properties_t,
) -> std::os::raw::c_int {
    if properties.is_null() {
        return 0;
    }
    // SAFETY: CEF passes a valid struct; cef_string_utf8_to_utf16 copies the
    // text into CEF-owned memory with its own destructor, which CEF frees.
    unsafe {
        let p = &mut *properties;
        let set = |field: &mut sys::cef_string_t, value: &str| {
            sys::cef_string_utf8_to_utf16(value.as_ptr().cast(), value.len(), field);
        };
        set(&mut p.wayland_app_id, APP_ID);
        set(&mut p.wm_class_name, APP_ID);
        set(&mut p.wm_class_class, WM_CLASS_CLASS);
    }
    1
}

/// Belt and braces for X11: set WM_CLASS (APP_ID/WM_CLASS_CLASS) on the native
/// window directly too (install_linux_window_properties covers X11 and
/// Wayland through CEF; this only matters if CEF ever ignores it).
#[cfg(target_os = "linux")]
pub(super) fn set_wm_class(window: &Window) {
    use std::ffi::CString;
    let xid = window.window_handle();
    let display = get_xdisplay();
    if xid == 0 || display.is_null() {
        return; // Wayland/ozone or not yet mapped: nothing to do.
    }
    let Ok(xlib) = x11_dl::xlib::Xlib::open() else {
        return;
    };
    let (Ok(name), Ok(class)) = (CString::new(APP_ID), CString::new(WM_CLASS_CLASS)) else {
        return;
    };
    let mut hint = x11_dl::xlib::XClassHint {
        res_name: name.as_ptr() as *mut _,
        res_class: class.as_ptr() as *mut _,
    };
    // SAFETY: `display` is CEF's live X display, `xid` our window, and the
    // hint strings outlive the calls.
    unsafe {
        (xlib.XSetClassHint)(display.cast(), xid, &mut hint);
        (xlib.XFlush)(display.cast());
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) fn set_wm_class(_window: &Window) {}
