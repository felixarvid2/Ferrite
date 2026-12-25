//! Zoom per site. Chromium does the remembering: a level set in a tab is the
//! host's, applies to all its tabs at once and is saved in the profile. Here:
//! keeping the address bar's figure right, starting private and AI windows
//! from the default, forgetting sites, and the default itself.

use super::{later, mcp::Who, prefs, State, TabId, WinId};
use crate::engine::{self, cef_str};
use cef::*;
use ferrite_core::zoom::{level, percent, site_of, sites, without};
use serde_json::{json, Value};
use std::collections::HashSet;

const PER_HOST: &str = "partition.per_host_zoom_levels";
const DEFAULT: &str = "partition.default_zoom_level";
/// Chromium's key for the profile's own storage partition.
const PARTITION: &str = "x";
const WATCH_MS: i64 = 700;

#[derive(Default)]
pub struct Zoom {
    /// Sites already visited by a private or AI context. Chromium starts such
    /// a context with a copy of the profile's zoom levels; it is undone at
    /// each site's first visit.
    seen: HashSet<(Option<Who>, String)>,
    /// Removed by the user while Chromium still holds them in memory, by
    /// profile (see `profile_of`).
    forgotten: HashSet<(u32, String)>,
    /// Workspaces whose sites are to be forgotten when they are first used.
    forget_later: HashSet<u32>,
    observers: Vec<Registration>,
    watching: bool,
}

pub fn start(s: &mut State) {
    apply_default(s);
    if let Some(ctx) = request_context_get_global_context() {
        observe(s, &ctx);
    }
}

fn observe(s: &mut State, ctx: &RequestContext) {
    let mut observer = ZoomObserver::new();
    let found = ctx.add_preference_observer(Some(&cef_str(PER_HOST)), Some(&mut observer));
    s.zoom.observers.extend(found);
}

/// The profile of a workspace with its own logins has loaded.
pub fn workspace_ready(s: &mut State, workspace: u32, ctx: &RequestContext) {
    set_default(s, Some(ctx));
    observe(s, ctx);
    if s.zoom.forget_later.remove(&workspace) {
        let hosts = hosts(Some(ctx));
        forget_in(s, workspace, Some(ctx), &hosts);
    }
}

/// The profiles that remember zoom: the user's own (0) and those of the
/// workspaces with their own logins, as far as they are loaded.
fn profiles(s: &State) -> Vec<(u32, Option<RequestContext>)> {
    let own = s.ws_contexts.iter().filter(|(w, _)| s.ws_ready.contains(w));
    std::iter::once((0, None))
        .chain(own.map(|(w, ctx)| (*w, Some(ctx.clone()))))
        .collect()
}

fn profile_of(s: &State, tab: TabId) -> u32 {
    let workspace = s.tabs.get(&tab).map_or(0, |t| t.workspace);
    if super::workspaces::own_logins(s, workspace) {
        workspace
    } else {
        0
    }
}

/// Write the default for new tabs. Chromium reads it when it starts.
pub fn apply_default(s: &State) {
    for (_, ctx) in profiles(s) {
        set_default(s, ctx.as_ref());
    }
}

fn set_default(s: &State, ctx: Option<&RequestContext>) {
    let value = match s.settings.default_zoom_percent {
        100 => json!({}),
        p => json!({ PARTITION: level(p) }),
    };
    if prefs::get(ctx, DEFAULT).as_ref() != Some(&value) {
        prefs::set(ctx, DEFAULT, &value);
    }
}

wrap_preference_observer! {
    struct ZoomObserver;

    impl PreferenceObserver {
        fn on_preference_changed(&self, _name: Option<&CefString>) {
            // A change by Ctrl+wheel has no other sign.
            later(refresh);
        }
    }
}

/// Read every tab's zoom again (a change applies to all tabs of the site).
pub fn refresh(s: &mut State) {
    let mut windows = HashSet::new();
    for t in s.tabs.values_mut() {
        let Some(host) = t.browser.as_ref().and_then(|b| b.host()) else {
            continue;
        };
        let now = percent(host.zoom_level());
        let default = percent(host.default_zoom_level());
        if (now, default) != (t.zoom_percent, t.zoom_default) {
            t.zoom_percent = now;
            t.zoom_default = default;
            windows.insert(t.win);
        }
    }
    for win in windows {
        s.mark_dirty(win);
    }
}

/// Private and AI contexts have no preference to watch: look now and then
/// while such a window is open.
pub fn watch(s: &mut State) {
    if s.zoom.watching {
        return;
    }
    s.zoom.watching = true;
    tick();
}

fn tick() {
    engine::post_local_delayed(WATCH_MS, || {
        super::with_state(|s| {
            if s.windows.values().any(|w| w.private || w.ai.is_some()) {
                refresh(s);
                tick();
            } else {
                s.zoom.watching = false;
            }
        });
    });
}

fn to_default(host: &BrowserHost) {
    host.set_zoom_level(host.default_zoom_level());
}

/// A tab's main frame shows `url` now.
pub fn committed(s: &mut State, tab: TabId, url: &str) {
    let Some(site) = site_of(url) else { return };
    let Some((win, host)) = s.tabs.get(&tab).and_then(|t| Some((t.win, t.host()?))) else {
        return;
    };
    let Some(w) = s.windows.get(&win) else { return };
    let reset = if w.private || w.ai.is_some() {
        s.zoom.seen.insert((w.ai, site))
    } else {
        let profile = profile_of(s, tab);
        s.zoom.forgotten.remove(&(profile, site))
    };
    if reset {
        to_default(&host);
    }
    refresh(s);
}

/// A window is gone, and maybe its context with it.
pub fn window_gone(s: &mut State) {
    let windows = &s.windows;
    s.zoom.seen.retain(|(who, _)| match who {
        Some(who) => windows.values().any(|w| w.ai == Some(*who)),
        None => windows.values().any(|w| w.private),
    });
}

fn hosts(ctx: Option<&RequestContext>) -> HashSet<String> {
    let list = prefs::get(ctx, PER_HOST).map(|v| sites(&v));
    list.unwrap_or_default().into_iter().map(|e| e.0).collect()
}

/// For the settings page.
pub fn list(s: &State) -> Value {
    let mut all = std::collections::BTreeMap::new();
    for (_, ctx) in profiles(s) {
        let found = prefs::get(ctx.as_ref(), PER_HOST).map(|v| sites(&v));
        for (host, percent) in found.unwrap_or_default() {
            all.entry(host).or_insert(percent);
        }
    }
    all.into_iter()
        .map(|(host, percent)| json!({ "host": host, "percent": percent }))
        .collect()
}

pub fn remove(s: &mut State, host: &str) {
    let hosts = HashSet::from([host.to_string()]);
    for (profile, ctx) in profiles(s) {
        forget_in(s, profile, ctx.as_ref(), &hosts);
    }
}

/// The sites with their own zoom say where the user has been.
pub fn clear(s: &mut State) {
    let loaded = profiles(s);
    let own = s.workspaces.list.iter().filter(|w| w.own_logins);
    let later = own
        .map(|w| w.id)
        .filter(|w| !loaded.iter().any(|(p, _)| p == w));
    s.zoom.forget_later.extend(later);
    for (profile, ctx) in loaded {
        let hosts = hosts(ctx.as_ref());
        forget_in(s, profile, ctx.as_ref(), &hosts);
    }
}

fn forget_in(s: &mut State, profile: u32, ctx: Option<&RequestContext>, hosts: &HashSet<String>) {
    // Put the open tabs that show one of them back.
    for t in s.tabs.values() {
        let shows = profile_of(s, t.id) == profile
            && !s.is_ephemeral(t.win)
            && site_of(&t.url).is_some_and(|h| hosts.contains(&h));
        if let Some(host) = t.host().filter(|_| shows) {
            to_default(&host);
        }
    }
    if let Some(mut value) = prefs::get(ctx, PER_HOST) {
        for host in hosts {
            value = without(&value, host);
        }
        prefs::set(ctx, PER_HOST, &value);
    }
    let gone = hosts.iter().map(|h| (profile, h.clone()));
    s.zoom.forgotten.extend(gone);
    later(refresh);
}

/// Ctrl+0 and the address bar's figure.
pub fn reset(s: &mut State, win: WinId) {
    if let Some(host) = s
        .active_tab(win)
        .and_then(|t| s.tabs.get(&t))
        .and_then(|t| t.host())
    {
        to_default(&host);
    }
    engine::post_local_delayed(150, || {
        super::with_state(refresh);
    });
}
