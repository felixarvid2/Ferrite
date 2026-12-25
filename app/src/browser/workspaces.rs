//! Workspaces: a window shows the tabs of one at a time (`Win::tabs`) and
//! keeps those of the others aside (`Win::parked`). Their browsers and views
//! stay as they are, hidden like any background tab.

use super::{scheme, tabs, theme, Parked, State, TabId, WinId, NEW_TAB_URL};
use anyhow::{bail, Result};
use cef::*;
use ferrite_core::i18n::{tf, tr};
use ferrite_core::workspaces::{data_dir, DEFAULT_ID};
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many there are, for the keyboard handler (which must not wait for the
/// state): with only the default one the keys belong to the page.
pub static COUNT: AtomicUsize = AtomicUsize::new(1);

/// Workspaces and tab groups are for normal windows of the standard edition.
pub fn offered(private: bool, ai: bool) -> bool {
    !ferrite_mcp::edition::MCP_EDITION && !private && !ai
}

pub fn here(s: &State, win: WinId) -> bool {
    s.windows
        .get(&win)
        .is_some_and(|w| offered(w.private, w.ai.is_some()))
}

pub fn own_logins(s: &State, workspace: u32) -> bool {
    s.workspaces.get(workspace).is_some_and(|w| w.own_logins)
}

/// The request context of a workspace's tabs (`None` = the profile's own).
pub fn context(s: &mut State, workspace: u32) -> Option<RequestContext> {
    if !own_logins(s, workspace) {
        return None;
    }
    if let Some(ctx) = s.ws_contexts.get(&workspace) {
        return Some(ctx.clone());
    }
    let dir = data_dir(&s.paths.cef_cache, workspace);
    let settings = RequestContextSettings {
        cache_path: CefString::from(dir.to_string_lossy().as_ref()),
        persist_session_cookies: 1,
        ..Default::default()
    };
    let mut handler = ContextReady::new(workspace);
    let Some(ctx) = request_context_create_context(Some(&settings), Some(&mut handler)) else {
        tracing::error!("could not create the context of workspace {workspace}");
        return None;
    };
    scheme::register(Some(&ctx));
    theme::apply_to_context(s, Some(&ctx));
    s.ws_contexts.insert(workspace, ctx.clone());
    Some(ctx)
}

wrap_request_context_handler! {
    struct ContextReady {
        workspace: u32,
    }

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, _request_context: Option<&mut RequestContext>) {
            // Preferences only take once the profile is loaded.
            let workspace = self.workspace;
            super::later(move |s| ready(s, workspace));
        }
    }
}

/// The profile of a workspace is loaded: its waiting tabs get their views.
fn ready(s: &mut State, workspace: u32) {
    let Some(ctx) = s.ws_contexts.get(&workspace).cloned() else {
        return;
    };
    theme::apply_to_context(s, Some(&ctx));
    super::spellcheck::apply(s, Some(&ctx));
    s.ws_ready.insert(workspace);
    super::zoom::workspace_ready(s, workspace, &ctx);
    let waiting = std::mem::take(&mut s.ws_waiting);
    for tab in waiting {
        let Some(t) = s.tabs.get(&tab) else { continue };
        let (win, of) = (t.win, t.workspace);
        if of != workspace {
            s.ws_waiting.push(tab);
            continue;
        }
        tabs::create_view(s, tab);
        if s.active_tab(win) == Some(tab) {
            tabs::activate(s, win, tab);
        }
    }
}

/// Can a browser be made for this tab yet? If not, it is made when the
/// workspace's profile has loaded.
pub fn ready_for(s: &mut State, tab: TabId, workspace: u32) -> bool {
    if !own_logins(s, workspace) {
        return true;
    }
    context(s, workspace);
    let ready = s.ws_ready.contains(&workspace);
    if !ready && !s.ws_waiting.contains(&tab) {
        s.ws_waiting.push(tab);
    }
    ready
}

/// Is this browser one of a workspace with its own logins?
pub fn is_own_context(browser: &Browser) -> bool {
    browser
        .host()
        .and_then(|h| h.request_context())
        .is_some_and(|c| c.is_global() == 0)
}

/// Write the list to disk and tell the windows.
pub fn save(s: &mut State) {
    COUNT.store(s.workspaces.list.len(), Ordering::Relaxed);
    if let Err(err) = s.workspaces.save(&s.paths.workspaces) {
        tracing::warn!("saving workspaces failed: {err:#}");
    }
    s.mark_all_dirty();
}

/// Put the tabs of the window's workspace aside and take out those of `to`.
/// The new ones are not shown yet: activate one next.
pub fn swap(s: &mut State, win: WinId, to: u32) {
    let Some(w) = s.windows.get(&win) else { return };
    if w.workspace == to || s.workspaces.get(to).is_none() {
        return;
    }
    if let Some(t) = w.active.and_then(|t| s.tabs.get_mut(&t)) {
        t.last_active = ferrite_core::now_ms();
        if let Some(view) = &t.view {
            view.set_visible(0);
        }
        if let Some(host) = t.host() {
            if host.is_fullscreen() != 0 {
                super::later(move |_| host.exit_fullscreen(1));
            }
        }
    }
    super::extensions::window_changed(s, win);
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    let incoming = w.parked.remove(&to).unwrap_or_default();
    let outgoing = Parked {
        tabs: std::mem::replace(&mut w.tabs, incoming.tabs),
        active: w.active.take(),
        groups: std::mem::replace(&mut w.groups, incoming.groups),
    };
    if !outgoing.tabs.is_empty() {
        w.parked.insert(w.workspace, outgoing);
    }
    w.previous_workspace = w.workspace;
    w.workspace = to;
    // Only remembered for the `activate` that follows.
    w.resume = incoming.active;
    s.mark_dirty(win);
    s.schedule_session_save();
}

/// Show workspace `to` in the window, with the tab last used there.
pub fn switch(s: &mut State, win: WinId, to: u32) {
    if !here(s, win) || s.workspaces.get(to).is_none() {
        return;
    }
    if s.windows.get(&win).is_none_or(|w| w.workspace == to) {
        return;
    }
    swap(s, win, to);
    resume(s, win);
}

/// Activate the tab the workspace was left at, or give it a first tab.
pub fn resume(s: &mut State, win: WinId) {
    let Some(w) = s.windows.get(&win) else { return };
    let tab = w
        .resume
        .filter(|t| w.tabs.contains(t))
        .or_else(|| w.tabs.first().copied());
    match tab {
        Some(tab) => tabs::activate(s, win, tab),
        None => {
            tabs::new_tab(s, win, NEW_TAB_URL, tabs::NewTab::foreground());
        }
    }
}

/// The workspace at this place in the list (keyboard).
pub fn switch_to_index(s: &mut State, win: WinId, index: usize) {
    if let Some(id) = s.workspaces.list.get(index).map(|w| w.id) {
        switch(s, win, id);
    }
}

/// Create (`id` = None) or change a workspace from the UI's form.
pub fn save_from_ui(
    s: &mut State,
    win: WinId,
    id: Option<u32>,
    name: &str,
    color: &str,
    own_logins: bool,
) -> Result<u32> {
    if !here(s, win) {
        bail!(tr("workspaces are not available in this window"));
    }
    let id = match id {
        Some(id) => {
            s.workspaces.update(id, name, color)?;
            id
        }
        None => {
            let id = s.workspaces.add(name, color, own_logins)?;
            save(s);
            switch(s, win, id);
            id
        }
    };
    save(s);
    Ok(id)
}

/// Every tab of a workspace, in all windows.
pub fn tabs_of(s: &State, workspace: u32) -> Vec<TabId> {
    s.windows
        .values()
        .flat_map(|w| {
            w.strip(workspace)
                .map(<[TabId]>::to_vec)
                .unwrap_or_default()
        })
        .collect()
}

/// Delete a workspace and close its tabs (the user has confirmed).
pub fn delete(s: &mut State, id: u32) {
    if id == DEFAULT_ID || s.workspaces.get(id).is_none() {
        return;
    }
    let windows: Vec<WinId> = s.windows.keys().copied().collect();
    for &win in &windows {
        if s.windows.get(&win).is_some_and(|w| w.workspace == id) {
            switch(s, win, DEFAULT_ID);
        }
    }
    // Cookies go now; the folder at the next start, when nothing holds it.
    let ctx = if own_logins(s, id) {
        context(s, id)
    } else {
        None
    };
    if let Some(cookies) = ctx.and_then(|c| c.cookie_manager(None)) {
        cookies.delete_cookies(None, None, None);
    }
    if s.workspaces.delete(id).is_err() {
        return;
    }
    let mut closing = Vec::new();
    for w in s.windows.values_mut() {
        if let Some(parked) = w.parked.remove(&id) {
            closing.extend(parked.tabs);
        }
        w.closed_tabs.forget_workspace(id);
        if w.previous_workspace == id {
            w.previous_workspace = DEFAULT_ID;
        }
    }
    for tab in closing {
        let Some(t) = s.tabs.get_mut(&tab) else {
            continue;
        };
        match t.host() {
            Some(host) => {
                t.closing = true;
                super::later(move |_| host.close_browser(1));
            }
            None => tabs::tab_closed(s, tab),
        }
    }
    s.ws_contexts.remove(&id);
    s.ws_ready.remove(&id);
    save(s);
    s.schedule_session_save();
}

/// Would moving the tab there load its page again (other cookies)?
pub fn reloads(s: &State, tab: TabId, to: u32) -> bool {
    let Some(from) = s.tabs.get(&tab).map(|t| t.workspace) else {
        return false;
    };
    from != to && (own_logins(s, from) || own_logins(s, to))
}

/// Move a tab of this window to another workspace. With other logins there,
/// its address is opened afresh and the old page is closed.
pub fn move_tab(s: &mut State, tab: TabId, to: u32) {
    let Some(t) = s.tabs.get(&tab) else { return };
    let (win, from, url, title, pinned) =
        (t.win, t.workspace, t.url.clone(), t.title.clone(), t.pinned);
    let Some(name) = s.workspaces.get(to).map(|w| w.display_name().to_string()) else {
        return;
    };
    if from == to || !here(s, win) || t.closing {
        return;
    }
    let reload = reloads(s, tab, to);
    let was_active = s.active_tab(win) == Some(tab);
    let opts = tabs::NewTab {
        background: true,
        lazy: true,
        pinned,
        title,
        workspace: Some(to),
        ..Default::default()
    };
    if reload {
        let Some(new) = tabs::new_tab(s, win, &url, opts) else {
            return;
        };
        // The other page is not to be had back with "reopen".
        if let Some(t) = s.tabs.get_mut(&tab) {
            t.url = String::new();
        }
        tabs::discard_for_good(s, tab);
        remember(s, win, to, new, was_active);
    } else {
        tabs::detach_from_strip(s, tab);
        tabs::put_into(s, win, tab, to);
        remember(s, win, to, tab, was_active);
    }
    let note = if reload {
        tf(
            "Moved to {name}: the page is loaded again, with that workspace's logins",
            &[("name", &name)],
        )
    } else {
        tf("Moved to {name}", &[("name", &name)])
    };
    s.ui_call(win, "toast", &serde_json::json!(note));
    s.mark_dirty(win);
    s.schedule_session_save();
}

/// The moved tab is the one to show when the user gets to its workspace. If
/// nothing is left where it came from, the user goes along.
fn remember(s: &mut State, win: WinId, to: u32, tab: TabId, was_active: bool) {
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    if let Some(parked) = w.parked.get_mut(&to) {
        if was_active || parked.active.is_none() {
            parked.active = Some(tab);
        }
    }
    let staying = w
        .tabs
        .iter()
        .any(|t| s.tabs.get(t).is_some_and(|t| !t.closing));
    if !staying {
        switch(s, win, to);
    } else if was_active {
        tabs::activate_neighbour(s, win);
    }
}

/// Flush and release the contexts before the engine shuts down.
pub fn shutdown(s: &mut State) {
    for (_, ctx) in s.ws_contexts.drain() {
        if let Some(cookies) = ctx.cookie_manager(None) {
            cookies.flush_store(None);
        }
    }
}

/// The contexts of all workspaces with their own logins, loaded or not.
pub fn all_contexts(s: &mut State) -> Vec<RequestContext> {
    let ids: Vec<u32> = s
        .workspaces
        .list
        .iter()
        .filter(|w| w.own_logins)
        .map(|w| w.id)
        .collect();
    ids.into_iter().filter_map(|id| context(s, id)).collect()
}

/// A colour for a new workspace or group, one after the other.
pub fn color_for(n: usize) -> String {
    let colors = ferrite_core::workspaces::COLORS;
    colors[1 + n % (colors.len() - 1)].to_string()
}
