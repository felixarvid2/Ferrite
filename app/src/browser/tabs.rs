//! Tab lifecycle: creation (including popups that become tabs), activation,
//! closing, reordering, pinning and navigation.

use super::{
    forms, later, next_id, scheme, window, BrowserRef, FindState, State, Tab, TabId, WinId,
};
use crate::engine::cef_str;
use cef::*;
use ferrite_core::closed_tabs::ClosedTab;
use ferrite_core::tab_groups::{self, Item, Join};
use ferrite_core::workspaces::DEFAULT_ID;
use std::cell::Cell;

#[derive(Default, Clone)]
pub struct NewTab {
    pub background: bool,
    pub index: Option<usize>,
    pub pinned: bool,
    /// Do not create the browser until the tab is first shown.
    pub lazy: bool,
    pub title: String,
    pub opener: Option<TabId>,
    /// Created by the AI (MCP `open_tab`, or a popup/link of an AI tab).
    pub ai: Option<super::mcp::Who>,
    /// Where it goes; else where its opener is, else what the window shows.
    pub workspace: Option<u32>,
    pub group: Option<u32>,
}

impl NewTab {
    pub fn foreground() -> Self {
        Self::default()
    }
}

thread_local! {
    /// Set by `on_before_popup`, read by the popup view callbacks that follow
    /// on the same stack (CEF calls them in that order on the UI thread).
    pub static PENDING_POPUP_DISPOSITION: Cell<Option<WindowOpenDisposition>> = const { Cell::new(None) };
    /// Requested popup size (width, height) from `window.open` features.
    pub static PENDING_POPUP_SIZE: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    static PENDING_POPUP_TAB: Cell<Option<TabId>> = const { Cell::new(None) };
}

fn empty_tab(id: TabId, win: WinId, url: &str, opts: &NewTab) -> Tab {
    Tab {
        id,
        win,
        view: None,
        browser: None,
        url: url.to_string(),
        title: opts.title.clone(),
        favicon: None,
        loading: false,
        progress: 0.0,
        can_back: false,
        can_forward: false,
        pinned: opts.pinned,
        crashed: false,
        closing: false,
        zoom_percent: 100,
        zoom_default: 100,
        reader: None,
        readerable: false,
        find: FindState::default(),
        media_video: false,
        media_audio: false,
        cert_error: false,
        last_active: ferrite_core::now_ms(),
        discarding: false,
        secure: None,
        ai: if opts.ai.is_some() {
            ferrite_mcp::policy::Control::Own
        } else {
            ferrite_mcp::policy::Control::None
        },
        ai_who: opts.ai.unwrap_or_default(),
        ai_taken_back: false,
        from_ai: false,
        load_seq: 0,
        workspace: opts.workspace.unwrap_or(DEFAULT_ID),
        group: opts.group,
    }
}

/// The tabs as `tab_groups` sees them.
pub fn items(s: &State, tabs: &[TabId]) -> Vec<Item> {
    tabs.iter()
        .map(|id| {
            s.tabs.get(id).map_or_else(Item::default, |t| Item {
                group: t.group,
                pinned: t.pinned,
            })
        })
        .collect()
}

/// Collapsed groups of a workspace in a window.
fn collapsed(s: &State, win: WinId, workspace: u32) -> Vec<u32> {
    s.windows.get(&win).map_or_else(Vec::new, |w| {
        w.groups_of(workspace)
            .iter()
            .filter(|g| g.collapsed)
            .map(|g| g.id)
            .collect()
    })
}

/// Fill in where a new tab of this window goes.
fn placed(s: &State, win: WinId, mut opts: NewTab) -> NewTab {
    let Some(w) = s.windows.get(&win) else {
        return opts;
    };
    let opener = opts
        .opener
        .and_then(|o| s.tabs.get(&o))
        .filter(|o| o.win == win);
    let workspace = opts
        .workspace
        .or(opener.map(|o| o.workspace))
        .unwrap_or(w.workspace);
    opts.workspace = Some(workspace);
    // Opened from a grouped tab: it joins the group.
    let group = opts.group.or_else(|| {
        opener
            .filter(|o| o.workspace == workspace)
            .and_then(|o| o.group)
    });
    opts.group =
        group.filter(|g| !opts.pinned && w.groups_of(workspace).iter().any(|x| x.id == *g));
    opts
}

/// Put an existing tab (already in `State::tabs`) into its workspace's strip:
/// at `opts.index`, else after its opener, else last.
fn insert(s: &mut State, win: WinId, id: TabId, opts: &NewTab) {
    let workspace = opts.workspace.unwrap_or(DEFAULT_ID);
    let Some(w) = s.windows.get(&win) else { return };
    let list = w
        .strip(workspace)
        .map(<[TabId]>::to_vec)
        .unwrap_or_default();
    let wanted = opts.index.unwrap_or_else(|| {
        opts.opener
            .and_then(|o| list.iter().position(|t| *t == o))
            .map_or(list.len(), |p| p + 1)
    });
    let index = tab_groups::insert_at(&items(s, &list), wanted, opts.group, opts.pinned);
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    if workspace == w.workspace {
        w.tabs.insert(index.min(w.tabs.len()), id);
    } else {
        let parked = w.parked.entry(workspace).or_default();
        parked.tabs.insert(index.min(parked.tabs.len()), id);
    }
}

pub fn new_tab(s: &mut State, win: WinId, url: &str, opts: NewTab) -> Option<TabId> {
    let w = s.windows.get(&win)?;
    let manager = super::extensions::takes(url);
    if manager && !w.all_tabs().is_empty() {
        return None;
    }
    let shown = w.workspace;
    let opts = placed(s, win, opts);
    let id = next_id();
    let url = if url.is_empty() || manager {
        super::NEW_TAB_URL
    } else {
        url
    };
    s.tabs.insert(id, empty_tab(id, win, url, &opts));
    insert(s, win, id, &opts);
    if !opts.lazy {
        create_view(s, id);
    }
    // A page in a workspace that is not shown does not take the user there.
    if !opts.background && (opts.workspace == Some(shown) || opts.opener.is_none()) {
        activate(s, win, id);
    }
    s.mark_dirty(win);
    s.schedule_session_save();
    Some(id)
}

/// Create the BrowserView (and so the browser) for a tab.
pub fn create_view(s: &mut State, tab: TabId) {
    let Some(t) = s.tabs.get(&tab) else { return };
    if t.view.is_some() {
        return;
    }
    let (win, url) = (t.win, t.url.clone());
    let private = s.is_private(win);
    let ai_win = s.windows.get(&win).and_then(|w| w.ai);
    let workspace = t.workspace;
    if !private && ai_win.is_none() && !super::workspaces::ready_for(s, tab, workspace) {
        return;
    }
    let mut ctx = match s.context_for_kind(private, ai_win) {
        Some(ctx) => Some(ctx),
        // A workspace's own logins.
        None if !private && ai_win.is_none() => super::workspaces::context(s, workspace),
        None => None,
    };
    let settings = window::browser_settings(s);
    let mut client = s.content_client.clone();
    let mut delegate = TabViewDelegate::new(tab);
    scheme::allow_internal(&url);
    // Scripts registered through DevTools (content blocking, login capture)
    // only reach the first page if the session exists before it loads.
    let deferred = url.starts_with("http")
        && (super::handlers::ADBLOCK.load(std::sync::atomic::Ordering::Relaxed)
            || super::inject::CAPTURE.load(std::sync::atomic::Ordering::Relaxed));
    if deferred {
        DEFERRED_LOAD.with(|d| d.borrow_mut().insert(tab, url.clone()));
    }
    let Some(view) = browser_view_create(
        Some(&mut client),
        Some(&cef_str(if deferred { "about:blank" } else { &url })),
        Some(&settings),
        None,
        ctx.as_mut(),
        Some(&mut delegate),
    ) else {
        tracing::error!("browser_view_create failed for {url}");
        return;
    };
    attach_view(s, tab, view);
}

fn attach_view(s: &mut State, tab: TabId, view: BrowserView) {
    let Some(t) = s.tabs.get_mut(&tab) else {
        return;
    };
    let win = t.win;
    view.set_visible(0);
    t.view = Some(view.clone());
    if let Some(w) = s.windows.get(&win) {
        let mut v = View::from(&view);
        w.content.add_child_view(Some(&mut v));
    }
}

/// A popup opened by a page in a tab disposition becomes a tab of the
/// opener's window (keeping `window.opener`).
fn adopt_popup(
    s: &mut State,
    opener: TabId,
    popup_tab: TabId,
    view: BrowserView,
    background: bool,
) {
    let Some(win) = s.tabs.get(&opener).map(|t| t.win) else {
        return;
    };
    adopt_into(s, win, opener, popup_tab, view, background);
}

/// A real popup (`window.open` with features, e.g. a login window) gets its
/// own Ferrite window, so the user can see which site it shows.
fn adopt_popup_window(
    s: &mut State,
    opener: TabId,
    popup_tab: TabId,
    view: BrowserView,
    size: Option<(i32, i32)>,
) {
    let private = s.tabs.get(&opener).is_some_and(|t| s.is_private(t.win));
    let ai = s
        .tabs
        .get(&opener)
        .and_then(|t| s.windows.get(&t.win))
        .and_then(|w| w.ai);
    let mut init = window::WindowInit {
        private,
        ai,
        workspace: window::workspace_of(s, Some(opener)),
        ..window::WindowInit::normal(vec![])
    };
    init.tabs.clear();
    if let Some((w, h)) = size {
        init.bounds = Some(Rect {
            x: 0,
            y: 0,
            width: w.clamp(320, 2000),
            height: (h + 90).clamp(260, 1600),
        });
    }
    let Some(win) = window::open_window(s, init) else {
        return;
    };
    adopt_into(s, win, opener, popup_tab, view, false);
}

fn adopt_into(
    s: &mut State,
    win: WinId,
    opener: TabId,
    popup_tab: TabId,
    view: BrowserView,
    background: bool,
) {
    // A popup of an AI-owned tab stays AI-owned (and in the AI context); a
    // popup of a handed-over tab is not handed over.
    let source = s.tabs.get(&opener).map(|t| (t.workspace, t.win));
    let opts = NewTab {
        background,
        opener: Some(opener),
        ai: s.ai_owner(opener),
        // It shares the opener's logins, also in a window of its own.
        workspace: source.map(|(ws, _)| ws),
        ..Default::default()
    };
    let opts = placed(s, win, opts);
    s.tabs
        .insert(popup_tab, empty_tab(popup_tab, win, "", &opts));
    insert(s, win, popup_tab, &opts);
    super::mcp::opened_from(s, opener, popup_tab);
    attach_view(s, popup_tab, view);
    let shown = s.windows.get(&win).map(|w| w.workspace);
    if !background && opts.workspace == shown {
        activate(s, win, popup_tab);
    }
    s.mark_dirty(win);
}

pub fn activate(s: &mut State, win: WinId, tab: TabId) {
    let Some(w) = s.windows.get(&win) else { return };
    let Some((workspace, group)) = s
        .tabs
        .get(&tab)
        .filter(|t| t.win == win)
        .map(|t| (t.workspace, t.group))
    else {
        return;
    };
    if !w.strip(workspace).is_some_and(|l| l.contains(&tab)) {
        return;
    }
    if workspace != w.workspace {
        super::workspaces::swap(s, win, workspace);
    }
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    if !w.tabs.contains(&tab) {
        return;
    }
    // A tab that is shown cannot be hidden in a collapsed group.
    if let Some(g) = w.groups.iter_mut().find(|g| Some(g.id) == group) {
        g.collapsed = false;
    }
    let previous = w.active;
    if previous != Some(tab) {
        super::suggest::dismiss(s, win);
    }
    if let Some(prev) = previous.filter(|p| *p != tab) {
        if let Some(t) = s.tabs.get_mut(&prev) {
            t.last_active = ferrite_core::now_ms();
        }
        if let Some(view) = s.tabs.get(&prev).and_then(|t| t.view.clone()) {
            view.set_visible(0);
        }
    }
    create_view(s, tab);
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    w.active = Some(tab);
    let content = w.content.clone();
    if let Some(t) = s.tabs.get_mut(&tab) {
        t.last_active = ferrite_core::now_ms();
    }
    let Some(t) = s.tabs.get(&tab) else {
        return;
    };
    if let Some(view) = &t.view {
        view.set_visible(1);
        content.layout();
        // The New Tab page has its own (autofocused) search box; only a
        // blank tab sends the cursor to the address bar.
        if t.url.is_empty() {
            focus_omnibox(s, win);
        } else {
            view.request_focus();
        }
    }
    window::update_title(s, win);
    s.mark_dirty(win);
    s.schedule_session_save();
}

/// Show the visible tab closest to the active one (which is going away or
/// being hidden). False if there is no other.
pub fn activate_neighbour(s: &mut State, win: WinId) -> bool {
    let Some(w) = s.windows.get(&win) else {
        return false;
    };
    let at = w
        .active
        .and_then(|a| w.tabs.iter().position(|t| *t == a))
        .unwrap_or(0);
    let mut hidden = collapsed(s, win, w.workspace);
    let mut list = items(s, &w.tabs);
    // The active tab itself does not count.
    let gone = u32::MAX;
    if let Some(item) = list.get_mut(at).filter(|_| w.active.is_some()) {
        item.group = Some(gone);
        hidden.push(gone);
    }
    let next = tab_groups::nearest_visible(&list, &hidden, at).and_then(|i| w.tabs.get(i).copied());
    match next {
        Some(next) => {
            activate(s, win, next);
            true
        }
        None => false,
    }
}

pub fn focus_omnibox(s: &mut State, win: WinId) {
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    if !w.ui_ready {
        w.pending_focus_omnibox = true;
        return;
    }
    w.ui_view.request_focus();
    if let Some(b) = w.ui_browser.as_ref().and_then(|b| b.host()) {
        b.set_focus(1);
    }
    s.ui_call(win, "focusOmnibox", &serde_json::Value::Null);
}

pub fn close_tab(s: &mut State, tab: TabId) {
    let Some(t) = s.tabs.get_mut(&tab) else {
        return;
    };
    if t.closing {
        return;
    }
    let win = t.win;
    match t.host() {
        Some(host) => {
            t.closing = true;
            // Runs beforeunload handlers; on_before_close finishes the job.
            host.close_browser(0);
        }
        None => tab_closed(s, tab),
    }
    s.mark_dirty(win);
}

/// The tab's browser is gone (or never existed): drop it from the window.
/// Alloy-style close step (from `do_close`): destroying the view finishes
/// closing the browser, after which `on_before_close` calls [`tab_closed`].
pub fn detach_view(s: &mut State, tab: TabId) {
    let Some(t) = s.tabs.get_mut(&tab) else {
        return;
    };
    let Some(view) = t.view.take() else { return };
    // A sleeping tab stays in the strip (see `tab_slept`).
    t.closing = !t.discarding;
    if let Some(w) = s.windows.get(&t.win) {
        let mut v = View::from(&view);
        w.content.remove_child_view(Some(&mut v));
    }
}

/// Drop groups that have no tab left.
pub fn prune_groups(s: &mut State, win: WinId) {
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    let used: std::collections::HashSet<u32> = w
        .all_tabs()
        .iter()
        .filter_map(|t| s.tabs.get(t).and_then(|t| t.group))
        .collect();
    w.groups.retain(|g| used.contains(&g.id));
    for parked in w.parked.values_mut() {
        parked.groups.retain(|g| used.contains(&g.id));
    }
}

/// Close a tab that is not to be kept or asked: no `beforeunload`.
pub fn discard_for_good(s: &mut State, tab: TabId) {
    let Some(t) = s.tabs.get_mut(&tab) else {
        return;
    };
    match t.host() {
        Some(host) => {
            t.closing = true;
            later(move |_| host.close_browser(1));
            // It is out of the strip at once.
            detach_from_strip(s, tab);
        }
        None => {
            detach_from_strip(s, tab);
            s.tabs.remove(&tab);
        }
    }
}

/// Take a tab out of its workspace's strip; the tab itself stays.
pub fn detach_from_strip(s: &mut State, tab: TabId) {
    let Some((win, workspace)) = s.tabs.get(&tab).map(|t| (t.win, t.workspace)) else {
        return;
    };
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    if workspace == w.workspace {
        if w.active == Some(tab) {
            // Still shown until another one is activated.
            if let Some(view) = s.tabs.get(&tab).and_then(|t| t.view.clone()) {
                view.set_visible(0);
            }
            w.active = None;
        }
        w.tabs.retain(|x| *x != tab);
    } else if let Some(parked) = w.parked.get_mut(&workspace) {
        let at = parked.tabs.iter().position(|x| *x == tab);
        parked.tabs.retain(|x| *x != tab);
        if parked.active == Some(tab) {
            parked.active = parked
                .tabs
                .get(at.unwrap_or(0).min(parked.tabs.len().saturating_sub(1)))
                .copied();
        }
        if parked.tabs.is_empty() {
            w.parked.remove(&workspace);
        }
    }
}

/// Put a tab that was detached into the strip of another workspace, outside
/// any group.
pub fn put_into(s: &mut State, win: WinId, tab: TabId, workspace: u32) {
    let Some(t) = s.tabs.get_mut(&tab) else {
        return;
    };
    t.workspace = workspace;
    t.group = None;
    let opts = NewTab {
        pinned: t.pinned,
        workspace: Some(workspace),
        ..Default::default()
    };
    insert(s, win, tab, &opts);
    prune_groups(s, win);
}

pub fn tab_closed(s: &mut State, tab: TabId) {
    super::passwords::tab_closed(s, tab);
    super::reader::forget(tab);
    s.sleep_checks.remove(&tab);
    let Some(t) = s.tabs.get(&tab) else { return };
    let (win, workspace, group) = (t.win, t.workspace, t.group);
    let Some(w) = s.windows.get(&win) else {
        s.tabs.remove(&tab);
        return;
    };
    let index = w
        .strip(workspace)
        .and_then(|l| l.iter().position(|x| *x == tab));
    let was_active = w.active == Some(tab);
    let shown = workspace == w.workspace;
    // (Not there: moved away, or its workspace has been deleted.)
    if index.is_some() {
        if was_active {
            // Hidden tabs of collapsed groups are passed over.
            let hidden = collapsed(s, win, workspace);
            let mut list = w.tabs.clone();
            let at = index.unwrap_or(0);
            list.retain(|x| *x != tab);
            let items = items(s, &list);
            let at = at.min(list.len().saturating_sub(1));
            let next = tab_groups::nearest_visible(&items, &hidden, at)
                .or_else(|| (!list.is_empty()).then_some(at))
                .and_then(|i| list.get(i).copied());
            if let Some(w) = s.windows.get_mut(&win) {
                w.resume = next;
            }
        }
        detach_from_strip(s, tab);
    }
    let Some(t) = s.tabs.remove(&tab) else { return };
    let kept = s.workspaces.get(workspace).is_some();
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    if let Some(view) = &t.view {
        let mut v = View::from(view);
        w.content.remove_child_view(Some(&mut v));
    }
    let Some(index) = index else {
        return;
    };
    if kept && t.url != super::NEW_TAB_URL && !t.url.is_empty() {
        w.closed_tabs.push(ClosedTab {
            url: t.url.clone(),
            title: t.title.clone(),
            pinned: t.pinned,
            index,
            workspace,
            group,
        });
    }
    let closing = w.closing;
    let empty = w.tabs.is_empty();
    // The last tab of a workspace: back to another one. Of the window: close.
    let other = w
        .parked
        .contains_key(&w.previous_workspace)
        .then_some(w.previous_workspace)
        .or_else(|| w.parked.keys().next().copied());
    let next = w.resume.filter(|_| was_active && shown);
    // A group may have lost its last tab, but "reopen" wants it back.
    prune_groups(s, win);
    if shown && empty {
        match other {
            Some(other) if !closing => super::workspaces::switch(s, win, other),
            _ => {
                if !closing {
                    window::close_window(s, win);
                }
                return;
            }
        }
    } else if let Some(next) = next {
        activate(s, win, next);
    }
    s.mark_dirty(win);
    s.schedule_session_save();
}

/// Move a tab to position `to` among the other tabs of its workspace.
pub fn move_tab(s: &mut State, tab: TabId, to: usize, join: Join) {
    let Some(t) = s.tabs.get(&tab) else { return };
    let (win, workspace) = (t.win, t.workspace);
    let Some(w) = s.windows.get(&win) else { return };
    let Some(mut list) = w.strip(workspace).map(<[TabId]>::to_vec) else {
        return;
    };
    let Some(from) = list.iter().position(|x| *x == tab) else {
        return;
    };
    // Only a group that the workspace has.
    let join = match join {
        Join::Set(Some(g)) if !w.groups_of(workspace).iter().any(|x| x.id == g) => Join::Infer,
        other => other,
    };
    let (at, group) = tab_groups::move_tab(&items(s, &list), from, to, join);
    list.remove(from);
    list.insert(at.min(list.len()), tab);
    if let Some(t) = s.tabs.get_mut(&tab) {
        t.group = group;
    }
    if let Some(w) = s.windows.get_mut(&win) {
        if workspace == w.workspace {
            w.tabs = list;
        } else if let Some(parked) = w.parked.get_mut(&workspace) {
            parked.tabs = list;
        }
    }
    prune_groups(s, win);
    s.mark_dirty(win);
    s.schedule_session_save();
}

pub fn set_pinned(s: &mut State, tab: TabId, pinned: bool) {
    let Some(t) = s.tabs.get_mut(&tab) else {
        return;
    };
    t.pinned = pinned;
    if pinned {
        t.group = None;
    }
    let (win, workspace) = (t.win, t.workspace);
    // Re-insert at the edge of the pinned tabs.
    let Some(list) = s.windows.get(&win).and_then(|w| w.strip(workspace)) else {
        return;
    };
    let pinned_count = list
        .iter()
        .filter(|x| **x != tab && s.tabs.get(x).is_some_and(|t| t.pinned))
        .count();
    move_tab(s, tab, pinned_count, Join::Set(None));
}

pub fn duplicate(s: &mut State, tab: TabId) {
    let Some(t) = s.tabs.get(&tab) else { return };
    let (win, url) = (t.win, t.url.clone());
    new_tab(
        s,
        win,
        &url,
        NewTab {
            opener: Some(tab),
            ..Default::default()
        },
    );
}

pub fn reopen_closed(s: &mut State, win: WinId) {
    let Some(closed) = s.windows.get_mut(&win).and_then(|w| w.closed_tabs.pop()) else {
        return;
    };
    let here = s.windows.get(&win).map(|w| w.workspace);
    let workspace = s.workspaces.get(closed.workspace).map(|w| w.id).or(here);
    new_tab(
        s,
        win,
        &closed.url,
        NewTab {
            index: Some(closed.index),
            pinned: closed.pinned,
            title: closed.title,
            workspace,
            group: closed.group,
            ..Default::default()
        },
    );
}

/// The tabs that can be seen (not hidden in a collapsed group).
fn visible(s: &State, win: WinId) -> Vec<TabId> {
    let Some(w) = s.windows.get(&win) else {
        return Vec::new();
    };
    let hidden = collapsed(s, win, w.workspace);
    w.tabs
        .iter()
        .zip(items(s, &w.tabs))
        .filter(|(_, item)| !tab_groups::hidden(*item, &hidden))
        .map(|(t, _)| *t)
        .collect()
}

pub fn cycle(s: &mut State, win: WinId, delta: isize) {
    let tabs = visible(s, win);
    if tabs.is_empty() {
        return;
    }
    let len = tabs.len() as isize;
    let cur = s
        .active_tab(win)
        .and_then(|a| tabs.iter().position(|t| *t == a))
        .unwrap_or(0) as isize;
    if let Some(next) = tabs.get((cur + delta).rem_euclid(len) as usize).copied() {
        activate(s, win, next);
    }
}

pub fn select_index(s: &mut State, win: WinId, index: Option<usize>) {
    let tabs = visible(s, win);
    let tab = match index {
        Some(i) => tabs.get(i).copied(),
        None => tabs.last().copied(),
    };
    if let Some(tab) = tab {
        activate(s, win, tab);
    }
}

/// Navigate a tab to user input (URL or search terms).
pub fn navigate(s: &mut State, tab: TabId, input: &str) {
    let url = s.resolve_input(input);
    if url.is_empty() {
        return;
    }
    super::mcp::user_navigates(s, tab);
    load_url(s, tab, &url);
}

pub fn load_url(s: &mut State, tab: TabId, url: &str) {
    load_quietly(s, tab, url);
    let Some(t) = s.tabs.get(&tab) else { return };
    if let (Some(view), true) = (&t.view, s.active_tab(t.win) == Some(tab)) {
        view.request_focus();
    }
}

/// [`load_url`] without moving the focus.
pub fn load_quietly(s: &mut State, tab: TabId, url: &str) {
    if super::extensions::takes(url) {
        return;
    }
    let Some(t) = s.tabs.get_mut(&tab) else {
        return;
    };
    t.url = url.to_string();
    t.crashed = false;
    let win = t.win;
    scheme::allow_internal(url);
    match t.main_frame() {
        Some(frame) => frame.load_url(Some(&cef_str(url))),
        None => create_view(s, tab),
    }
    s.mark_dirty(win);
}

pub fn browser_created(s: &mut State, tab: TabId, browser: Browser) {
    s.browsers
        .insert(browser.identifier(), BrowserRef::Tab(tab));
    let Some(t) = s.tabs.get_mut(&tab) else {
        // Popup windows/devtools made by CEF itself: not our tabs.
        s.browsers.remove(&browser.identifier());
        return;
    };
    t.browser = Some(browser);
    let win = t.win;
    super::mcp::sync_tab(s, tab);
    s.mark_dirty(win);
}

thread_local! {
    /// Web tabs start on about:blank and load their URL once that page has
    /// loaded: content-blocking scripts registered through DevTools only
    /// reach the first real page if the DevTools session exists before its
    /// navigation starts (see inject.rs). Tab id -> URL until the browser
    /// exists, then browser id -> URL until about:blank has loaded.
    static DEFERRED_LOAD: std::cell::RefCell<std::collections::HashMap<TabId, String>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static DEFERRED_START: std::cell::RefCell<std::collections::HashMap<i32, String>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// The browser of `tab` exists (UI thread, inside CEF's callback).
fn deferred_created(tab: TabId, browser: &mut Browser) {
    if let Some(url) = DEFERRED_LOAD.with(|d| d.borrow_mut().remove(&tab)) {
        super::inject::attach(browser);
        DEFERRED_START.with(|d| d.borrow_mut().insert(browser.identifier(), url));
    }
}

/// Is `browser_id` still on the about:blank placeholder of a deferred load?
pub fn is_deferred(browser_id: i32) -> bool {
    DEFERRED_START.with(|d| d.borrow().contains_key(&browser_id))
}

/// The main frame of a content browser finished loading: start a deferred
/// first navigation.
pub fn deferred_start(browser: &mut Browser) {
    deferred_start_after(browser.clone(), 0);
}

/// Longest the first navigation waits for the login-capture registration.
const CAPTURE_WAIT_MS: i64 = 1000;

fn deferred_start_after(browser: Browser, waited_ms: i64) {
    // The capture script must be known to the renderer before the page loads.
    if waited_ms < CAPTURE_WAIT_MS && super::inject::capture_waiting(browser.identifier()) {
        crate::engine::post_local_delayed(20, move || {
            deferred_start_after(browser, waited_ms + 20)
        });
        return;
    }
    let Some(url) = DEFERRED_START.with(|d| d.borrow_mut().remove(&browser.identifier())) else {
        return;
    };
    if let Some(frame) = browser.main_frame() {
        frame.load_url(Some(&cef_str(&url)));
    }
}

/// May this tab be unloaded now, as far as the browser knows by itself?
fn idle(s: &State, t: &Tab, cutoff: i64) -> bool {
    !s.windows.values().any(|w| w.active == Some(t.id))
        && t.browser.is_some()
        && !t.pinned
        && !t.closing
        && !t.discarding
        && !t.loading
        && !t.media_audio
        && !t.media_video
        && t.ai == ferrite_mcp::policy::Control::None
        && t.last_active < cutoff
        && !t.url.starts_with("ferrite:")
}

fn sleep_cutoff(s: &State) -> Option<i64> {
    let minutes = s.settings.tab_sleep_minutes;
    (minutes > 0).then(|| ferrite_core::now_ms() - i64::from(minutes) * 60_000)
}

/// Tab sleeping: unload background tabs that have not been used for a while
/// (they reload when selected). Skips pinned tabs, tabs using the camera or
/// microphone, tabs that are loading, and pages that would lose something
/// (see `forms`). Runs once a minute.
pub fn sleep_idle_tabs(s: &mut State) {
    let Some(cutoff) = sleep_cutoff(s) else {
        return;
    };
    let candidates: Vec<(TabId, Browser)> = s
        .tabs
        .values()
        .filter(|t| idle(s, t, cutoff) && !s.sleep_checks.contains(&t.id))
        .filter_map(|t| Some((t.id, t.browser.clone()?)))
        .collect();
    for (tab, browser) in candidates {
        s.sleep_checks.insert(tab);
        // Outside the state borrow: DevTools calls may call back at once.
        crate::engine::post_local(move || {
            let id = browser.identifier();
            forms::inspect(browser, forms::Want::Sleep, move |report| {
                later(move |s| sleep_if_safe(s, tab, id, report));
            });
        });
    }
}

/// The page has been looked at. When in doubt it stays.
fn sleep_if_safe(s: &mut State, tab: TabId, browser_id: i32, report: forms::Report) {
    s.sleep_checks.remove(&tab);
    let Some(cutoff) = sleep_cutoff(s) else {
        return;
    };
    let still = s.tabs.get(&tab).is_some_and(|t| {
        idle(s, t, cutoff)
            && t.browser
                .as_ref()
                .is_some_and(|b| b.identifier() == browser_id)
    });
    if !still || !report.complete || report.handler || report.dirty || report.audible {
        tracing::debug!("not putting tab {tab} to sleep: {report:?}");
        return;
    }
    let Some(t) = s.tabs.get_mut(&tab) else {
        return;
    };
    tracing::info!("putting idle tab to sleep: {}", t.url);
    t.discarding = true;
    if let Some(host) = t.host() {
        later(move |_| host.close_browser(1));
    }
}

/// A sleeping tab's browser is gone: keep the tab as a lazy one.
pub fn tab_slept(s: &mut State, tab: TabId) {
    super::reader::forget(tab);
    let Some(t) = s.tabs.get_mut(&tab) else {
        return;
    };
    let win = t.win;
    if let Some(view) = t.view.take() {
        if let Some(w) = s.windows.get(&win) {
            let mut v = View::from(&view);
            w.content.remove_child_view(Some(&mut v));
        }
    }
    if let Some(t) = s.tabs.get_mut(&tab) {
        t.browser = None;
        t.reader = None;
        t.readerable = false;
        t.discarding = false;
        t.loading = false;
    }
    super::mcp::sync_tab(s, tab);
    s.mark_dirty(win);
}

wrap_browser_view_delegate! {
    pub struct TabViewDelegate {
        tab_id: TabId,
    }

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn on_browser_created(&self, _view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            let Some(mut browser) = browser.cloned() else { return };
            let tab = self.tab_id;
            deferred_created(tab, &mut browser);
            // Login capture needs its DevTools session before the first
            // navigation (see inject::capture_ensure).
            super::inject::capture_ensure(&mut browser);
            super::inject::video_zoom(&mut browser);
            later(move |s| browser_created(s, tab, browser));
        }

        fn delegate_for_popup_browser_view(
            &self,
            _view: Option<&mut BrowserView>,
            _settings: Option<&BrowserSettings>,
            _client: Option<&mut Client>,
            _is_devtools: ::std::os::raw::c_int,
        ) -> Option<BrowserViewDelegate> {
            let id = next_id();
            PENDING_POPUP_TAB.with(|p| p.set(Some(id)));
            Some(TabViewDelegate::new(id))
        }

        fn on_popup_browser_view_created(
            &self,
            _view: Option<&mut BrowserView>,
            popup: Option<&mut BrowserView>,
            is_devtools: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let popup_tab = PENDING_POPUP_TAB.with(|p| p.take());
            let disposition = PENDING_POPUP_DISPOSITION.with(|p| p.take());
            let (Some(popup), Some(popup_tab)) = (popup.cloned(), popup_tab) else { return 0 };
            if is_devtools != 0 {
                // CEF creates a default top-level window for DevTools.
                return 0;
            }
            let size = PENDING_POPUP_SIZE.with(|p| p.take());
            let opener = self.tab_id;
            match disposition {
                Some(d) if d == WindowOpenDisposition::NEW_FOREGROUND_TAB || d == WindowOpenDisposition::NEW_BACKGROUND_TAB => {
                    let background = d == WindowOpenDisposition::NEW_BACKGROUND_TAB;
                    later(move |s| adopt_popup(s, opener, popup_tab, popup, background));
                }
                _ => later(move |s| adopt_popup_window(s, opener, popup_tab, popup, size)),
            }
            1
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}
