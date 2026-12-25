//! Tab groups. Their tabs are kept next to each other (`ferrite_core::
//! tab_groups`); the group of a tab is `Tab::group`, the list of a
//! workspace's groups is beside its tabs.

use super::{tabs, workspaces, State, TabId, WinId, NEW_TAB_URL};
use anyhow::{bail, Result};
use ferrite_core::tab_groups::{self, Group, Join};

/// Make a new group of this tab. Returns its id.
pub fn create(s: &mut State, tab: TabId) -> Option<u32> {
    let t = s.tabs.get(&tab)?;
    let (win, ws) = (t.win, t.workspace);
    if t.pinned || !workspaces::here(s, win) {
        return None;
    }
    let id = super::next_id();
    let w = s.windows.get_mut(&win)?;
    let count = w.group_count();
    w.groups_mut(ws)?.push(Group {
        id,
        name: String::new(),
        color: workspaces::color_for(count),
        collapsed: false,
    });
    set(s, tab, Some(id));
    Some(id)
}

/// Put a tab into a group of its workspace, or take it out (`None`).
pub fn set(s: &mut State, tab: TabId, group: Option<u32>) {
    let Some(t) = s.tabs.get(&tab) else { return };
    let (win, ws, old) = (t.win, t.workspace, t.group);
    let Some(w) = s.windows.get(&win) else { return };
    if t.pinned || old == group {
        return;
    }
    if group.is_some_and(|g| !w.groups_of(ws).iter().any(|x| x.id == g)) {
        return;
    }
    let Some(list) = w.strip(ws) else { return };
    let others: Vec<TabId> = list.iter().copied().filter(|x| *x != tab).collect();
    let items = tabs::items(s, &others);
    // To the end of the group it joins, or just after the one it leaves.
    let at = group
        .or(old)
        .and_then(|g| tab_groups::run(&items, g))
        .map_or_else(
            || list.iter().position(|x| *x == tab).unwrap_or(0),
            |(_, last)| last + 1,
        );
    tabs::move_tab(s, tab, at, Join::Set(group));
}

fn find(s: &State, win: WinId, id: u32) -> Option<&Group> {
    s.windows.get(&win)?.groups.iter().find(|g| g.id == id)
}

/// The tabs of a group of the window's current workspace.
pub fn tabs_in(s: &State, win: WinId, id: u32) -> Vec<TabId> {
    s.windows.get(&win).map_or_else(Vec::new, |w| {
        w.tabs
            .iter()
            .copied()
            .filter(|t| s.tabs.get(t).is_some_and(|t| t.group == Some(id)))
            .collect()
    })
}

pub fn set_collapsed(s: &mut State, win: WinId, id: u32, collapsed: bool) {
    let Some(w) = s.windows.get_mut(&win) else {
        return;
    };
    let Some(group) = w.groups.iter_mut().find(|g| g.id == id) else {
        return;
    };
    group.collapsed = collapsed;
    let active_inside = w
        .active
        .and_then(|t| s.tabs.get(&t))
        .is_some_and(|t| t.group == Some(id));
    if collapsed && active_inside && !tabs::activate_neighbour(s, win) {
        // Everything is hidden: a tab of its own outside the group.
        tabs::new_tab(s, win, NEW_TAB_URL, tabs::NewTab::foreground());
    }
    s.mark_dirty(win);
    s.schedule_session_save();
}

pub fn toggle(s: &mut State, win: WinId, id: u32) {
    if let Some(collapsed) = find(s, win, id).map(|g| g.collapsed) {
        set_collapsed(s, win, id, !collapsed);
    }
}

/// Name and colour. The name may be empty.
pub fn update(s: &mut State, win: WinId, id: u32, name: &str, color: &str) -> Result<()> {
    let name = if name.trim().is_empty() {
        String::new()
    } else {
        ferrite_core::workspaces::clean_name(name)?
    };
    let color = ferrite_core::workspaces::valid_color(color)?;
    let Some(group) = s
        .windows
        .get_mut(&win)
        .and_then(|w| w.groups.iter_mut().find(|g| g.id == id))
    else {
        bail!("no such group");
    };
    group.name = name;
    group.color = color;
    s.mark_dirty(win);
    s.schedule_session_save();
    Ok(())
}

pub fn ungroup(s: &mut State, win: WinId, id: u32) {
    for tab in tabs_in(s, win, id) {
        if let Some(t) = s.tabs.get_mut(&tab) {
            t.group = None;
        }
    }
    tabs::prune_groups(s, win);
    s.mark_dirty(win);
    s.schedule_session_save();
}

pub fn close(s: &mut State, win: WinId, id: u32) {
    // The last tab first, so that the group does not have to be re-shown.
    for tab in tabs_in(s, win, id).into_iter().rev() {
        tabs::close_tab(s, tab);
    }
}

/// Move a whole group to position `to` among the other tabs.
pub fn move_group(s: &mut State, win: WinId, id: u32, to: usize) {
    let Some(w) = s.windows.get(&win) else { return };
    let items = tabs::items(s, &w.tabs);
    let order = tab_groups::move_group(&items, id, to);
    let moved: Vec<TabId> = order
        .iter()
        .filter_map(|&i| w.tabs.get(i).copied())
        .collect();
    if let Some(w) = s.windows.get_mut(&win) {
        if moved.len() == w.tabs.len() {
            w.tabs = moved;
        }
    }
    s.mark_dirty(win);
    s.schedule_session_save();
}
