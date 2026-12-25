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
    /// Removed by the user while Chromium still holds them in memory.
    forgotten: HashSet<String>,
    observer: Option<Registration>,
    watching: bool,
}

pub fn start(s: &mut State) {
    apply_default(s);
    if let Some(ctx) = request_context_get_global_context() {
        let mut observer = ZoomObserver::new();
        s.zoom.observer =
            ctx.add_preference_observer(Some(&cef_str(PER_HOST)), Some(&mut observer));
    }
}

/// Write the default for new tabs. Chromium reads it when it starts.
pub fn apply_default(s: &State) {
    let value = match s.settings.default_zoom_percent {
        100 => json!({}),
        p => json!({ PARTITION: level(p) }),
    };
    if prefs::get(None, DEFAULT).as_ref() != Some(&value) {
        prefs::set(None, DEFAULT, &value);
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
        s.zoom.forgotten.remove(&site)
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

/// For the settings page.
pub fn list() -> Value {
    let list = prefs::get(None, PER_HOST)
        .map(|v| sites(&v))
        .unwrap_or_default();
    json!(list
        .into_iter()
        .map(|(host, percent)| json!({ "host": host, "percent": percent }))
        .collect::<Vec<_>>())
}

/// Put the open tabs of the profile that show one of `hosts` back.
fn reset_tabs(s: &State, hosts: &HashSet<String>) {
    for t in s.tabs.values() {
        if s.is_ephemeral(t.win) || !site_of(&t.url).is_some_and(|h| hosts.contains(&h)) {
            continue;
        }
        if let Some(host) = t.host() {
            to_default(&host);
        }
    }
}

pub fn remove(s: &mut State, host: &str) {
    forget(s, HashSet::from([host.to_string()]));
}

/// The sites with their own zoom say where the user has been.
pub fn clear(s: &mut State) {
    let hosts = prefs::get(None, PER_HOST)
        .map(|v| sites(&v))
        .unwrap_or_default()
        .into_iter()
        .map(|(host, _)| host)
        .collect();
    forget(s, hosts);
}

fn forget(s: &mut State, hosts: HashSet<String>) {
    reset_tabs(s, &hosts);
    if let Some(mut value) = prefs::get(None, PER_HOST) {
        for host in &hosts {
            value = without(&value, host);
        }
        prefs::set(None, PER_HOST, &value);
    }
    s.zoom.forgotten.extend(hosts);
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
