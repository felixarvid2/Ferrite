//! Saving and restoring open windows/tabs (also used for crash recovery: the
//! session is written continuously with `clean_exit = false`).

use super::{tabs, window, State, TabId, NEW_TAB_URL};
use crate::LaunchOptions;
use cef::*;
use ferrite_core::session::{ParkedSnapshot, Session, TabSnapshot, WindowSnapshot};
use ferrite_core::settings::StartupMode;
use ferrite_core::workspaces::DEFAULT_ID;

/// The tabs of one strip, and which of them is the active one.
fn strip(s: &State, list: &[TabId], active: Option<TabId>) -> (Vec<TabSnapshot>, usize) {
    let tabs = list
        .iter()
        .filter_map(|t| s.tabs.get(t))
        .filter(|t| !t.closing)
        .map(|t| TabSnapshot {
            url: t.url.clone(),
            title: t.title.clone(),
            pinned: t.pinned,
            group: t.group,
        })
        .collect();
    let active = active
        .and_then(|a| list.iter().position(|t| *t == a))
        .unwrap_or(0);
    (tabs, active)
}

pub fn snapshot(s: &State) -> Session {
    let mut windows = Vec::new();
    for w in s.windows.values() {
        if w.private || w.ai.is_some() || w.closing {
            continue;
        }
        let (tabs, active) = strip(s, &w.tabs, w.active);
        let parked: Vec<ParkedSnapshot> = w
            .parked
            .iter()
            .map(|(&workspace, p)| {
                let (tabs, active) = strip(s, &p.tabs, p.active);
                ParkedSnapshot {
                    workspace,
                    tabs,
                    active,
                    groups: p.groups.clone(),
                }
            })
            .filter(|p| !p.tabs.is_empty())
            .collect();
        if tabs.is_empty() && parked.is_empty() {
            continue;
        }
        let (mut x, mut y, mut width, mut height, mut maximized) = (0, 0, 1280, 800, false);
        if let Some(win) = &w.window {
            let b = win.bounds();
            (x, y, width, height) = (b.x, b.y, b.width, b.height);
            maximized = win.is_maximized() != 0;
        }
        windows.push(WindowSnapshot {
            x,
            y,
            width,
            height,
            maximized,
            tabs,
            active,
            workspace: w.workspace,
            groups: w.groups.clone(),
            parked,
        });
    }
    Session {
        windows,
        clean_exit: false,
        saved_at: ferrite_core::now_ms(),
    }
}

/// Write the session (unless frozen by closing the last window).
pub fn save(s: &mut State, force: bool) {
    if s.session_frozen && !force {
        return;
    }
    let session = snapshot(s);
    if let Err(err) = session.save(&s.paths.session) {
        tracing::warn!("saving session failed: {err:#}");
    }
}

pub fn mark_clean_exit(s: &mut State) {
    let mut session = Session::load(&s.paths.session).unwrap_or_default();
    session.clean_exit = true;
    if let Err(err) = session.save(&s.paths.session) {
        tracing::warn!("saving session failed: {err:#}");
    }
}

fn tab_inits(tabs: Vec<TabSnapshot>) -> Vec<window::TabInit> {
    tabs.into_iter()
        .map(|t| window::TabInit {
            url: t.url,
            title: t.title,
            pinned: t.pinned,
            group: t.group,
        })
        .collect()
}

/// A saved window, with its workspaces. Tabs of a workspace that has been
/// deleted are dropped; those of one that is unknown otherwise (a damaged
/// list) go to the default one.
fn window_init(s: &State, snap: WindowSnapshot) -> window::WindowInit {
    let mut strips = vec![ParkedSnapshot {
        workspace: snap.workspace.max(DEFAULT_ID),
        tabs: snap.tabs,
        active: snap.active,
        groups: snap.groups,
    }];
    strips.extend(snap.parked);
    strips.retain(|p| !s.workspaces.remove.contains(&p.workspace));
    let mut orphans = Vec::new();
    strips.retain_mut(|p| {
        let known = s.workspaces.get(p.workspace).is_some();
        if !known {
            orphans.append(&mut p.tabs);
        }
        known
    });
    if !orphans.is_empty() {
        for t in &mut orphans {
            t.group = None;
        }
        match strips.iter_mut().find(|p| p.workspace == DEFAULT_ID) {
            Some(p) => p.tabs.append(&mut orphans),
            None => strips.push(ParkedSnapshot {
                workspace: DEFAULT_ID,
                tabs: orphans,
                ..Default::default()
            }),
        }
    }
    let shown = strips
        .iter()
        .position(|p| p.workspace == snap.workspace.max(DEFAULT_ID) && !p.tabs.is_empty())
        .or_else(|| strips.iter().position(|p| !p.tabs.is_empty()));
    let current = shown.map(|i| strips.remove(i)).unwrap_or_default();
    let mut init = window::WindowInit::normal(vec![]);
    if !current.tabs.is_empty() {
        init.workspace = current.workspace;
        init.groups = current.groups;
        init.active = current.active;
        init.tabs = tab_inits(current.tabs);
    }
    init.parked = strips
        .into_iter()
        .map(|p| window::ParkedInit {
            workspace: p.workspace,
            active: p.active,
            groups: p.groups,
            tabs: tab_inits(p.tabs),
        })
        .collect();
    init.bounds = Some(Rect {
        x: snap.x,
        y: snap.y,
        width: snap.width,
        height: snap.height,
    });
    init.maximized = snap.maximized;
    init
}

fn startup_page(s: &State) -> String {
    match s.settings.startup {
        StartupMode::Homepage if !s.settings.homepage.is_empty() => s.settings.homepage.clone(),
        _ => NEW_TAB_URL.to_string(),
    }
}

pub fn restore_or_open(s: &mut State, launch: &LaunchOptions) {
    let urls: Vec<String> = launch.urls.iter().map(|u| s.resolve_input(u)).collect();
    if launch.private {
        window::open_window(s, window::WindowInit::private(urls));
        return;
    }

    let previous = Session::load(&s.paths.session);
    let crashed = previous
        .as_ref()
        .is_some_and(|p| !p.clean_exit && !p.is_empty());
    if crashed {
        tracing::warn!("previous session did not exit cleanly");
    }
    let restore = s.settings.startup == StartupMode::RestoreSession
        || (crashed && s.settings.restore_after_crash);

    let mut first_window = None;
    if let (true, Some(previous)) = (restore, previous) {
        for snap in previous.windows {
            if let Some(id) = window::open_window(s, window_init(s, snap)) {
                first_window.get_or_insert(id);
            }
        }
    }

    match first_window {
        Some(win) => {
            for url in urls {
                tabs::new_tab(s, win, &url, tabs::NewTab::foreground());
            }
        }
        None => {
            let urls = if urls.is_empty() {
                vec![startup_page(s)]
            } else {
                urls
            };
            window::open_window(s, window::WindowInit::normal(urls));
        }
    }
    // From now on an unclean exit is detectable.
    save(s, true);
}
