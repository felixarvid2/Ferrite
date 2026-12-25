//! The main ("⋮") menu, drawn natively by CEF Views.

use super::extension_hub;
use super::{commands, later, WinId};
use crate::engine::cef_str;
use cef::*;
use ferrite_core::commands::Command;
use ferrite_core::i18n::{tf, tr};
use ferrite_core::workspaces::color_label;

const ITEMS: &[(i32, &str, Option<Command>)] = &[
    (1, "New tab\tCtrl+T", Some(Command::NewTab)),
    (2, "New window\tCtrl+N", Some(Command::NewWindow)),
    (
        3,
        "New private window\tCtrl+Shift+N",
        Some(Command::NewPrivateWindow),
    ),
    (0, "", None),
    (4, "History\tCtrl+H", Some(Command::History)),
    (5, "Downloads\tCtrl+J", Some(Command::Downloads)),
    (6, "Bookmarks\tCtrl+Shift+O", Some(Command::Bookmarks)),
    (EXTENSIONS_ITEM, "Extensions", Some(Command::Extensions)),
    (
        7,
        "Show bookmarks bar\tCtrl+Shift+B",
        Some(Command::ToggleBookmarksBar),
    ),
    (0, "", None),
    (8, "Zoom in\tCtrl++", Some(Command::ZoomIn)),
    (9, "Zoom out\tCtrl+-", Some(Command::ZoomOut)),
    (10, "Reset zoom\tCtrl+0", Some(Command::ZoomReset)),
    (11, "Full screen\tF11", Some(Command::Fullscreen)),
    (0, "", None),
    (12, "Find in page…\tCtrl+F", Some(Command::Find)),
    (READER_ITEM, "Reader view\tF9", Some(Command::ReaderMode)),
    (13, "Print…\tCtrl+P", Some(Command::Print)),
    (14, "View page source\tCtrl+U", Some(Command::ViewSource)),
    (15, "Developer tools\tF12", Some(Command::DevTools)),
    (
        AGENT_ITEM,
        "Ask the agent\tCtrl+Shift+A",
        Some(Command::AskAgent),
    ),
    (0, "", None),
    (16, "Settings", Some(Command::Settings)),
    (17, "Quit\tCtrl+Shift+Q", Some(Command::Quit)),
];

/// The label of an entry of [`ITEMS`] or [`TAB_ITEMS`] in the user's language.
fn item_label(label: &'static str) -> &'static str {
    match label {
        "New tab\tCtrl+T" => tr("New tab\tCtrl+T"),
        "New window\tCtrl+N" => tr("New window\tCtrl+N"),
        "New private window\tCtrl+Shift+N" => tr("New private window\tCtrl+Shift+N"),
        "History\tCtrl+H" => tr("History\tCtrl+H"),
        "Downloads\tCtrl+J" => tr("Downloads\tCtrl+J"),
        "Bookmarks\tCtrl+Shift+O" => tr("Bookmarks\tCtrl+Shift+O"),
        "Extensions" => tr("Extensions"),
        "Show bookmarks bar\tCtrl+Shift+B" => tr("Show bookmarks bar\tCtrl+Shift+B"),
        "Zoom in\tCtrl++" => tr("Zoom in\tCtrl++"),
        "Zoom out\tCtrl+-" => tr("Zoom out\tCtrl+-"),
        "Reset zoom\tCtrl+0" => tr("Reset zoom\tCtrl+0"),
        "Full screen\tF11" => tr("Full screen\tF11"),
        "Find in page…\tCtrl+F" => tr("Find in page…\tCtrl+F"),
        "Reader view\tF9" => tr("Reader view\tF9"),
        "Print…\tCtrl+P" => tr("Print…\tCtrl+P"),
        "View page source\tCtrl+U" => tr("View page source\tCtrl+U"),
        "Developer tools\tF12" => tr("Developer tools\tF12"),
        "Ask the agent\tCtrl+Shift+A" => tr("Ask the agent\tCtrl+Shift+A"),
        "Settings" => tr("Settings"),
        "Quit\tCtrl+Shift+Q" => tr("Quit\tCtrl+Shift+Q"),
        "Reload" => tr("Reload"),
        "Duplicate" => tr("Duplicate"),
        "Pin tab" => tr("Pin tab"),
        "Close tab" => tr("Close tab"),
        "Close other tabs" => tr("Close other tabs"),
        "Close tabs to the right" => tr("Close tabs to the right"),
        "Reopen closed tab" => tr("Reopen closed tab"),
        _ => "",
    }
}

/// Menu id of reader view (only on a page that can be read).
const READER_ITEM: i32 = 21;

/// Menu id of the window with the extensions (only where they run).
const EXTENSIONS_ITEM: i32 = 20;

/// Menu id of the AI agent's panel (only where there is an agent).
const AGENT_ITEM: i32 = 19;

const WORKSPACES_ITEM: i32 = 23;
const NEW_GROUP: i32 = 120;
const LEAVE_GROUP: i32 = 121;
const ADD_GROUP_MENU: i32 = 122;
const MOVE_MENU: i32 = 123;
const GROUP_TOGGLE: i32 = 401;
const GROUP_RENAME: i32 = 402;
const GROUP_UNGROUP: i32 = 403;
const GROUP_CLOSE: i32 = 404;
const GROUP_COLOR_MENU: i32 = 405;
const GROUP_COLOR: i32 = 410;
const WORKSPACE_NEW: i32 = 50_000;
const WORKSPACE_EDIT: i32 = 50_001;
const WORKSPACE_DELETE: i32 = 50_002;
/// Plus the workspace's id (these are above every other id of the menus).
const WORKSPACE_SWITCH: i32 = 100_000;
/// Plus a group id, or a workspace id, in a tab's menu. Group ids come from
/// the counter of all ids, which stays far below the gap between these.
const ADD_TO_GROUP: i32 = 1_000_000;
const MOVE_TO: i32 = 1_000_000_000;

/// Menu id of "Tabs from other devices" (only with a paired device).
const DEVICES_ITEM: i32 = 22;
const SEND_MENU: i32 = 124;
/// The first device in "Send to device"; the others follow.
const SEND_TO: i32 = 600;

/// Add an entry whose label may carry its shortcut after a tab character. The
/// menu only shows the shortcut (in its own column); the keys are handled in
/// `keyboard`.
fn add_entry(model: &MenuModel, id: i32, label: &str) {
    let (text, shortcut) = label.split_once('\t').unwrap_or((label, ""));
    model.add_item(id, Some(&cef_str(text)));
    if let Some(k) = Shortcut::parse(shortcut) {
        model.set_accelerator(id, k.key, k.shift as i32, k.ctrl as i32, 0);
    }
}

#[derive(Debug, PartialEq)]
struct Shortcut {
    /// Windows virtual key code.
    key: i32,
    ctrl: bool,
    shift: bool,
}

impl Shortcut {
    fn parse(text: &str) -> Option<Shortcut> {
        let (ctrl, rest) = match text.strip_prefix("Ctrl+") {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (shift, name) = match rest.strip_prefix("Shift+") {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        let key = match name {
            "+" => 0xBB,
            "-" => 0xBD,
            _ => match name.strip_prefix('F').and_then(|n| n.parse::<i32>().ok()) {
                Some(n @ 1..=12) => 0x6F + n,
                Some(_) => return None,
                None => {
                    let mut chars = name.chars();
                    let c = chars.next().filter(char::is_ascii_alphanumeric)?;
                    if chars.next().is_some() {
                        return None;
                    }
                    c.to_ascii_uppercase() as i32
                }
            },
        };
        Some(Shortcut { key, ctrl, shift })
    }
}

/// Menu id of the "Update available" item (opens the release page).
const UPDATE_ITEM: i32 = 18;

pub fn show(s: &super::State, win: WinId, x: i32, y: i32) {
    let Some(w) = s.windows.get(&win) else { return };
    let Some(window) = w.window.clone() else {
        return;
    };
    let update = super::updates::available(s);
    let mut delegate = MainMenuDelegate::new(win, update.as_ref().map(|u| u.url.clone()));
    let Some(model) = menu_model_create(Some(&mut delegate)) else {
        return;
    };
    if let Some(u) = &update {
        model.add_item(
            UPDATE_ITEM,
            Some(&cef_str(&tf(
                "Update available: {version}",
                &[("version", &u.version)],
            ))),
        );
        model.add_separator();
    }
    for (id, label, _) in ITEMS {
        if *id == 0 {
            model.add_separator();
        } else if match *id {
            AGENT_ITEM => super::agent::offered(w.private, w.ai.is_some()),
            EXTENSIONS_ITEM => super::extensions::shown(s, win),
            READER_ITEM => w.active.is_some_and(|t| super::reader::offered(s, t)),
            _ => true,
        } {
            add_entry(&model, *id, item_label(label));
        }
        // Below "History".
        if *id == 4 && super::sync::has_devices(s, win) {
            model.add_item(DEVICES_ITEM, Some(&cef_str(tr("Tabs from other devices"))));
        }
        // Below the bookmarks entries.
        if *id == 6 && super::workspaces::offered(w.private, w.ai.is_some()) {
            if let Some(sub) = model.add_sub_menu(WORKSPACES_ITEM, Some(&cef_str(tr("Workspaces"))))
            {
                workspace_items(s, w, &sub);
            }
        }
    }
    if s.settings.show_bookmarks_bar {
        let label = tr("Hide bookmarks bar\tCtrl+Shift+B");
        let label = label.split('\t').next().unwrap_or(label);
        model.set_label(7, Some(&cef_str(label)));
    }
    // (x, y) is relative to the UI view; menus take screen coordinates.
    let mut point = Point { x, y };
    w.ui_view.convert_point_to_screen(Some(&mut point));
    let mut model = model;
    window.show_menu(Some(&mut model), Some(&point), MenuAnchorPosition::TOPRIGHT);
}

wrap_menu_model_delegate! {
    struct MainMenuDelegate {
        win: WinId,
        update_url: Option<String>,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _menu_model: Option<&mut MenuModel>, command_id: ::std::os::raw::c_int, _event_flags: EventFlags) {
            if command_id >= WORKSPACE_NEW {
                let win = self.win;
                later(move |s| workspace_command(s, win, command_id));
                return;
            }
            if command_id == UPDATE_ITEM {
                if let Some(url) = self.update_url.clone() {
                    let win = self.win;
                    later(move |s| {
                        super::tabs::new_tab(s, win, &url, super::tabs::NewTab::foreground());
                    });
                }
                return;
            }
            if command_id == DEVICES_ITEM {
                let win = self.win;
                later(move |s| commands::open_internal(s, win, "ferrite://history/#devices"));
                return;
            }
            let Some(command) = ITEMS.iter().find(|(id, _, _)| *id == command_id).and_then(|(_, _, c)| *c) else {
                return;
            };
            let win = self.win;
            later(move |s| commands::exec(s, win, command));
        }
    }
}

const MANAGE_ITEM: i32 = 201;
const STORE_ITEM: i32 = 202;
/// The first extension; the others follow.
const FIRST_EXTENSION: i32 = 300;
const PIN_MENU: i32 = 203;
const FIRST_PIN: i32 = 2300;

/// The menu of the extensions button. A choice opens the extension's popup
/// where the menu was.
pub fn show_extensions(s: &super::State, win: WinId, x: i32, y: i32) {
    let Some(w) = s.windows.get(&win) else { return };
    let Some(window) = w.window.clone() else {
        return;
    };
    let list = &s.extensions.list;
    let ids = list.iter().map(|e| e.id.clone()).collect();
    let mut delegate = ExtensionsMenuDelegate::new(win, ids, x, y);
    let Some(mut model) = menu_model_create(Some(&mut delegate)) else {
        return;
    };
    for (id, e) in (FIRST_EXTENSION..).zip(list) {
        let name = e.name.replace('&', "&&");
        let label = if e.enabled {
            name
        } else {
            tf("{name} (off)", &[("name", &name)])
        };
        model.add_item(id, Some(&cef_str(&label)));
        model.set_enabled(id, e.enabled as i32);
    }
    if !list.is_empty() {
        model.add_separator();
        if let Some(sub) = model.add_sub_menu(PIN_MENU, Some(&cef_str(tr("Show in toolbar")))) {
            for (id, e) in (FIRST_PIN..).zip(list) {
                sub.add_check_item(id, Some(&cef_str(&e.name.replace('&', "&&"))));
                sub.set_checked(id, extension_hub::is_shown(s, &e.id) as i32);
            }
        }
    }
    model.add_item(MANAGE_ITEM, Some(&cef_str(tr("Manage extensions"))));
    model.add_item(STORE_ITEM, Some(&cef_str("Chrome Web Store")));
    let mut point = Point { x, y };
    w.ui_view.convert_point_to_screen(Some(&mut point));
    window.show_menu(Some(&mut model), Some(&point), MenuAnchorPosition::TOPRIGHT);
}

wrap_menu_model_delegate! {
    struct ExtensionsMenuDelegate {
        win: WinId,
        ids: Vec<String>,
        x: i32,
        y: i32,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _menu_model: Option<&mut MenuModel>, command_id: ::std::os::raw::c_int, _event_flags: EventFlags) {
            let (win, x, y) = (self.win, self.x, self.y);
            match command_id {
                MANAGE_ITEM => later(super::extensions::open_manager),
                STORE_ITEM => later(move |s| super::extensions::open_store(s, win)),
                _ => {
                    let pin = command_id >= FIRST_PIN;
                    let first = if pin { FIRST_PIN } else { FIRST_EXTENSION };
                    let index = usize::try_from(command_id - first).ok();
                    let Some(id) = index.and_then(|i| self.ids.get(i)).cloned() else { return };
                    later(move |s| match pin {
                        true => {
                            let show = !extension_hub::is_shown(s, &id);
                            extension_hub::show_button(s, &id, show);
                        }
                        false => extension_hub::click(s, win, &id, x, y),
                    });
                }
            }
        }
    }
}

const OPTIONS_ITEM: i32 = 204;
const HIDE_ITEM: i32 = 205;
/// The extension's own entries.
const FIRST_OWN: i32 = 300;

/// The menu of one extension's button, with the entries it has added.
pub fn show_extension(s: &super::State, win: WinId, id: &str, x: i32, y: i32) {
    let (Some(w), Some(section)) = (s.windows.get(&win), extension_hub::button_section(s, id))
    else {
        return;
    };
    let Some(window) = w.window.clone() else {
        return;
    };
    let choices = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut delegate = ExtensionMenuDelegate::new(win, id.to_string(), choices.clone());
    let Some(mut model) = menu_model_create(Some(&mut delegate)) else {
        return;
    };
    let mut list = Vec::new();
    extension_hub::add_items(&mut model, &section, FIRST_OWN, &mut list);
    if !list.is_empty() {
        model.add_separator();
    }
    choices.replace(list);
    let options = super::extensions::find(s, id).is_some_and(|e| e.options.is_some());
    model.add_item(OPTIONS_ITEM, Some(&cef_str(tr("Options"))));
    model.set_enabled(OPTIONS_ITEM, options as i32);
    model.add_item(HIDE_ITEM, Some(&cef_str(tr("Hide from toolbar"))));
    model.add_separator();
    model.add_item(MANAGE_ITEM, Some(&cef_str(tr("Manage extensions"))));
    let mut point = Point { x, y };
    w.ui_view.convert_point_to_screen(Some(&mut point));
    window.show_menu(Some(&mut model), Some(&point), MenuAnchorPosition::TOPRIGHT);
}

wrap_menu_model_delegate! {
    struct ExtensionMenuDelegate {
        win: WinId,
        id: String,
        choices: std::rc::Rc<std::cell::RefCell<Vec<(String, serde_json::Value)>>>,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _menu_model: Option<&mut MenuModel>, command_id: ::std::os::raw::c_int, _event_flags: EventFlags) {
            let (win, id) = (self.win, self.id.clone());
            match command_id {
                MANAGE_ITEM => later(super::extensions::open_manager),
                OPTIONS_ITEM => later(move |s| extension_hub::options(s, win, &id)),
                HIDE_ITEM => later(move |s| extension_hub::show_button(s, &id, false)),
                _ => {
                    let index = usize::try_from(command_id - FIRST_OWN).ok();
                    let choice = self.choices.try_borrow().ok().and_then(|c| c.get(index?).cloned());
                    if let Some((_, item)) = choice {
                        later(move |s| {
                            let tab = s.active_tab(win);
                            extension_hub::chosen(s, tab, &id, item, None);
                        });
                    }
                }
            }
        }
    }
}

const TAB_ITEMS: &[(i32, &str)] = &[
    (101, "Reload"),
    (102, "Duplicate"),
    (103, "Pin tab"),
    (0, ""),
    (104, "Close tab"),
    (105, "Close other tabs"),
    (106, "Close tabs to the right"),
    (0, ""),
    (107, "Reopen closed tab"),
];

pub fn show_tab_menu(
    s: &super::State,
    win: WinId,
    tab: super::TabId,
    x: i32,
    y: i32,
    from_side: bool,
) {
    let Some(w) = s.windows.get(&win) else { return };
    let Some(window) = w.window.clone() else {
        return;
    };
    let pinned = s.tabs.get(&tab).is_some_and(|t| t.pinned);
    let targets = match s.tabs.get(&tab) {
        Some(t) => super::sync::targets(s, win, &t.url),
        None => Vec::new(),
    };
    let ids = targets.iter().map(|(id, _)| id.clone()).collect();
    let mut delegate = TabMenuDelegate::new(win, tab, ids);
    let Some(mut model) = menu_model_create(Some(&mut delegate)) else {
        return;
    };
    for (id, label) in TAB_ITEMS {
        if *id == 0 {
            model.add_separator();
        } else {
            let label = if *id == 103 && pinned {
                tr("Unpin tab")
            } else {
                item_label(label)
            };
            model.add_item(*id, Some(&cef_str(label)));
        }
    }
    model.set_enabled(107, (!w.closed_tabs.is_empty()) as i32);
    if !targets.is_empty() {
        model.add_separator();
        if let Some(sub) = model.add_sub_menu(SEND_MENU, Some(&cef_str(tr("Send to device")))) {
            for (id, (_, name)) in (SEND_TO..).zip(&targets) {
                sub.add_item(id, Some(&cef_str(&name.replace('&', "&&"))));
            }
        }
    }
    organise_items(s, w, tab, &model);
    // "Let AI control this tab" only while AI control is on and the tab can
    // be handed over; a controlled tab offers to take it back.
    // The agent of the panel has an item of its own.
    let agent = agent_of(s, win, tab);
    if let Some(controlled) = super::mcp::menu_state(s, agent, tab) {
        model.add_separator();
        let label = if controlled {
            tr("Take back control from the agent")
        } else {
            tr("Let the agent control this tab")
        };
        model.add_item(109, Some(&cef_str(label)));
    }
    if let Some(controlled) = super::mcp::menu_state(s, super::mcp::Who::Client, tab) {
        model.add_separator();
        let label = if controlled {
            tr("Take back control from AI")
        } else {
            tr("Let AI control this tab")
        };
        model.add_item(108, Some(&cef_str(label)));
    }
    let mut point = Point { x, y };
    match (from_side, &w.side_view) {
        (true, Some(side)) => side.convert_point_to_screen(Some(&mut point)),
        _ => w.ui_view.convert_point_to_screen(Some(&mut point)),
    };
    window.show_menu(Some(&mut model), Some(&point), MenuAnchorPosition::TOPLEFT);
}

/// "Add to group" and "Move to workspace" in a tab's menu.
fn organise_items(s: &super::State, w: &super::Win, tab: super::TabId, model: &MenuModel) {
    if !super::workspaces::offered(w.private, w.ai.is_some()) {
        return;
    }
    let Some(t) = s.tabs.get(&tab) else { return };
    model.add_separator();
    if !t.pinned {
        model.add_item(NEW_GROUP, Some(&cef_str(tr("Add to new group"))));
        let others: Vec<_> = w.groups.iter().filter(|g| Some(g.id) != t.group).collect();
        if !others.is_empty() {
            if let Some(sub) =
                model.add_sub_menu(ADD_GROUP_MENU, Some(&cef_str(tr("Add to group"))))
            {
                for g in others {
                    let name = if g.name.is_empty() {
                        tf(
                            "Unnamed group ({color})",
                            &[("color", &color_label(&g.color).to_lowercase())],
                        )
                    } else {
                        g.name.replace('&', "&&")
                    };
                    let id = i32::try_from(g.id).unwrap_or(0);
                    sub.add_item(ADD_TO_GROUP + id, Some(&cef_str(&name)));
                }
            }
        }
        if t.group.is_some() {
            model.add_item(LEAVE_GROUP, Some(&cef_str(tr("Remove from group"))));
        }
    }
    if s.workspaces.list.len() > 1 {
        if let Some(sub) = model.add_sub_menu(MOVE_MENU, Some(&cef_str(tr("Move to workspace")))) {
            for ws in s.workspaces.list.iter().filter(|x| x.id != t.workspace) {
                let mut name = ws.display_name().replace('&', "&&");
                if super::workspaces::reloads(s, tab, ws.id) {
                    name = tf("{name} (reloads the page)", &[("name", &name)]);
                }
                let id = i32::try_from(ws.id).unwrap_or(0);
                sub.add_item(MOVE_TO + id, Some(&cef_str(&name)));
            }
        }
    }
}

/// The workspaces (the current one checked), and what can be done with them.
fn workspace_items(s: &super::State, w: &super::Win, model: &MenuModel) {
    for ws in &s.workspaces.list {
        let id = WORKSPACE_SWITCH + i32::try_from(ws.id).unwrap_or(0);
        model.add_check_item(id, Some(&cef_str(&ws.display_name().replace('&', "&&"))));
        model.set_checked(id, (ws.id == w.workspace) as i32);
    }
    model.add_separator();
    model.add_item(WORKSPACE_NEW, Some(&cef_str(tr("New workspace…"))));
    model.add_item(WORKSPACE_EDIT, Some(&cef_str(tr("Edit workspace…"))));
    model.add_item(WORKSPACE_DELETE, Some(&cef_str(tr("Delete workspace…"))));
    if w.workspace == ferrite_core::workspaces::DEFAULT_ID {
        model.set_enabled(WORKSPACE_DELETE, 0);
    }
}

fn workspace_command(s: &mut super::State, win: WinId, id: i32) {
    let Some(current) = s.windows.get(&win).map(|w| w.workspace) else {
        return;
    };
    match id {
        WORKSPACE_NEW => edit_form(s, win, "editWorkspace", serde_json::Value::Null),
        WORKSPACE_EDIT => edit_form(s, win, "editWorkspace", current.into()),
        WORKSPACE_DELETE => super::confirm::delete_workspace(s, win, current),
        _ => {
            let ws = u32::try_from(id - WORKSPACE_SWITCH).unwrap_or(0);
            super::workspaces::switch(s, win, ws);
        }
    }
}

/// Open the form for a workspace or group in the toolbar area.
fn edit_form(s: &mut super::State, win: WinId, method: &str, id: serde_json::Value) {
    let Some(w) = s.windows.get(&win) else { return };
    w.ui_view.request_focus();
    if let Some(host) = w.ui_browser.as_ref().and_then(|b| b.host()) {
        host.set_focus(1);
    }
    s.ui_call(win, method, &id);
}

/// The menu of the workspace button.
pub fn show_workspaces(s: &super::State, win: WinId, x: i32, y: i32, from_side: bool) {
    let Some(w) = s.windows.get(&win) else { return };
    let (Some(window), true) = (
        w.window.clone(),
        super::workspaces::offered(w.private, w.ai.is_some()),
    ) else {
        return;
    };
    let mut delegate = WorkspaceMenuDelegate::new(win);
    let Some(mut model) = menu_model_create(Some(&mut delegate)) else {
        return;
    };
    workspace_items(s, w, &model);
    let mut point = Point { x, y };
    match (from_side, &w.side_view) {
        (true, Some(side)) => side.convert_point_to_screen(Some(&mut point)),
        _ => w.ui_view.convert_point_to_screen(Some(&mut point)),
    };
    window.show_menu(Some(&mut model), Some(&point), MenuAnchorPosition::TOPLEFT);
}

wrap_menu_model_delegate! {
    struct WorkspaceMenuDelegate {
        win: WinId,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _menu_model: Option<&mut MenuModel>, command_id: ::std::os::raw::c_int, _event_flags: EventFlags) {
            let win = self.win;
            later(move |s| workspace_command(s, win, command_id));
        }
    }
}

/// The menu of a tab group's header.
pub fn show_group_menu(s: &super::State, win: WinId, group: u32, x: i32, y: i32, from_side: bool) {
    let Some(w) = s.windows.get(&win) else { return };
    let (Some(window), Some(g)) = (w.window.clone(), w.groups.iter().find(|g| g.id == group))
    else {
        return;
    };
    let mut delegate = GroupMenuDelegate::new(win, group);
    let Some(mut model) = menu_model_create(Some(&mut delegate)) else {
        return;
    };
    let label = if g.collapsed {
        tr("Expand")
    } else {
        tr("Collapse")
    };
    model.add_item(GROUP_TOGGLE, Some(&cef_str(label)));
    model.add_item(GROUP_RENAME, Some(&cef_str(tr("Rename…"))));
    if let Some(sub) = model.add_sub_menu(GROUP_COLOR_MENU, Some(&cef_str(tr("Colour")))) {
        for (id, color) in (GROUP_COLOR..).zip(ferrite_core::workspaces::COLORS) {
            sub.add_check_item(id, Some(&cef_str(&color_label(color))));
            sub.set_checked(id, (g.color == color) as i32);
        }
    }
    model.add_separator();
    model.add_item(GROUP_UNGROUP, Some(&cef_str(tr("Ungroup"))));
    model.add_item(GROUP_CLOSE, Some(&cef_str(tr("Close group"))));
    let mut point = Point { x, y };
    match (from_side, &w.side_view) {
        (true, Some(side)) => side.convert_point_to_screen(Some(&mut point)),
        _ => w.ui_view.convert_point_to_screen(Some(&mut point)),
    };
    window.show_menu(Some(&mut model), Some(&point), MenuAnchorPosition::TOPLEFT);
}

fn group_command(s: &mut super::State, win: WinId, group: u32, id: i32) {
    use super::groups;
    let Some((name, color)) = s
        .windows
        .get(&win)
        .and_then(|w| w.groups.iter().find(|g| g.id == group))
        .map(|g| (g.name.clone(), g.color.clone()))
    else {
        return;
    };
    match id {
        GROUP_TOGGLE => groups::toggle(s, win, group),
        GROUP_RENAME => edit_form(s, win, "editGroup", group.into()),
        GROUP_UNGROUP => groups::ungroup(s, win, group),
        GROUP_CLOSE => groups::close(s, win, group),
        _ => {
            let picked = usize::try_from(id - GROUP_COLOR)
                .ok()
                .and_then(|i| ferrite_core::workspaces::COLORS.get(i));
            let color = picked.map_or(color, |c| c.to_string());
            let _ = groups::update(s, win, group, &name, &color);
        }
    }
}

wrap_menu_model_delegate! {
    struct GroupMenuDelegate {
        win: WinId,
        group: u32,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _menu_model: Option<&mut MenuModel>, command_id: ::std::os::raw::c_int, _event_flags: EventFlags) {
            let (win, group) = (self.win, self.group);
            later(move |s| group_command(s, win, group, command_id));
        }
    }
}

fn tab_menu_command(s: &mut super::State, win: WinId, tab: super::TabId, id: i32) {
    use super::{confirm, groups, tabs};
    match id {
        NEW_GROUP => {
            if let Some(group) = groups::create(s, tab) {
                edit_form(s, win, "editGroup", group.into());
            }
            return;
        }
        LEAVE_GROUP => return groups::set(s, tab, None),
        _ if id >= MOVE_TO => {
            return confirm::move_tab(s, tab, u32::try_from(id - MOVE_TO).unwrap_or(0));
        }
        _ if id >= ADD_TO_GROUP => {
            return groups::set(s, tab, u32::try_from(id - ADD_TO_GROUP).ok());
        }
        _ => {}
    }
    match id {
        101 => {
            if let Some(b) = s.tabs.get(&tab).and_then(|t| t.browser.clone()) {
                b.reload();
            }
        }
        102 => tabs::duplicate(s, tab),
        103 => {
            let pinned = s.tabs.get(&tab).is_some_and(|t| t.pinned);
            tabs::set_pinned(s, tab, !pinned);
        }
        104 => tabs::close_tab(s, tab),
        105 | 106 => {
            let Some(w) = s.windows.get(&win) else { return };
            let pos = w.tabs.iter().position(|t| *t == tab).unwrap_or(0);
            let victims: Vec<_> = w
                .tabs
                .iter()
                .enumerate()
                .filter(|(i, t)| **t != tab && (id == 105 || *i > pos))
                .filter(|(_, t)| !s.tabs.get(t).is_some_and(|t| t.pinned))
                .map(|(_, t)| *t)
                .collect();
            for t in victims {
                tabs::close_tab(s, t);
            }
        }
        107 => tabs::reopen_closed(s, win),
        108 => super::mcp::toggle(s, super::mcp::Who::Client, tab),
        109 => {
            if let Some(win) = s.tabs.get(&tab).map(|t| t.win) {
                super::mcp::toggle(s, agent_of(s, win, tab), tab);
            }
        }
        _ => {}
    }
}

wrap_menu_model_delegate! {
    struct TabMenuDelegate {
        win: WinId,
        tab: super::TabId,
        devices: Vec<String>,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _menu_model: Option<&mut MenuModel>, command_id: ::std::os::raw::c_int, _event_flags: EventFlags) {
            let (win, tab) = (self.win, self.tab);
            let device = usize::try_from(command_id - SEND_TO).ok();
            if let Some(to) = device.and_then(|i| self.devices.get(i)).cloned() {
                later(move |s| super::sync::send_tab(s, tab, &to));
                return;
            }
            later(move |s| tab_menu_command(s, win, tab, command_id));
        }
    }
}

/// Per-site ad blocking menu (shield button): a disabled count line and the
/// switch for the active tab's site.
pub fn show_blocking_menu(s: &super::State, win: WinId, x: i32, y: i32) {
    let Some(w) = s.windows.get(&win) else { return };
    let Some(window) = w.window.clone() else {
        return;
    };
    let Some(tab) = w.active else { return };
    let Some(t) = s.tabs.get(&tab) else { return };
    let Some(site) = ferrite_core::blocker::site_key(&t.url) else {
        return;
    };
    let off = ferrite_core::blocker::is_exception(&s.settings.adblock_exceptions, &t.url);
    let count = t
        .browser
        .as_ref()
        .map_or(0, |b| super::handlers::blocked_count(b.identifier()));
    let mut delegate = BlockingMenuDelegate::new(win, tab, site.clone());
    let Some(mut model) = menu_model_create(Some(&mut delegate)) else {
        return;
    };
    let blocked = tf("{n} blocked on {site}", &[("n", &count), ("site", &site)]);
    model.add_item(201, Some(&cef_str(&blocked)));
    model.set_enabled(201, 0);
    model.add_separator();
    let label = if off {
        tr("Turn on blocking on this site")
    } else {
        tr("Turn off blocking on this site")
    };
    model.add_item(202, Some(&cef_str(label)));
    let mut point = Point { x, y };
    w.ui_view.convert_point_to_screen(Some(&mut point));
    window.show_menu(Some(&mut model), Some(&point), MenuAnchorPosition::TOPRIGHT);
}

/// Switch blocking off/on for `site`, save, and reload the tab.
fn toggle_site_blocking(s: &mut super::State, tab: super::TabId, site: &str) {
    let list = &mut s.settings.adblock_exceptions;
    if let Some(i) = list.iter().position(|e| e == site) {
        list.remove(i);
    } else {
        list.push(site.to_string());
        list.sort();
    }
    s.save_settings();
    super::handlers::apply_exceptions(s);
    if let Some(b) = s.tabs.get(&tab).and_then(|t| t.browser.clone()) {
        b.reload();
    }
    s.mark_all_dirty();
}

wrap_menu_model_delegate! {
    struct BlockingMenuDelegate {
        win: WinId,
        tab: super::TabId,
        site: String,
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _menu_model: Option<&mut MenuModel>, command_id: ::std::os::raw::c_int, _event_flags: EventFlags) {
            if command_id != 202 {
                return;
            }
            let (tab, site) = (self.tab, self.site.clone());
            let _ = self.win;
            later(move |s| toggle_site_blocking(s, tab, &site));
        }
    }
}

/// The agent that a tab's menu is about: the one that has it (which may be that
/// of another window), or else that of the window's own panel.
fn agent_of(s: &super::State, win: WinId, tab: super::TabId) -> super::mcp::Who {
    match s.tabs.get(&tab) {
        Some(t)
            if t.ai != ferrite_mcp::policy::Control::None
                && matches!(t.ai_who, super::mcp::Who::Agent(_)) =>
        {
            t.ai_who
        }
        _ => super::mcp::Who::Agent(win),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_static_entry_has_a_label() {
        let entries = ITEMS.iter().map(|(_, label, _)| label);
        for label in entries.chain(TAB_ITEMS.iter().map(|(_, label)| label)) {
            assert_eq!(item_label(label), *label);
        }
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn every_shortcut_of_the_menu_is_understood() {
        for (_, label, _) in ITEMS {
            if let Some((_, shortcut)) = label.split_once('\t') {
                assert!(Shortcut::parse(shortcut).is_some(), "{shortcut}");
            }
        }
        let parse = |s| Shortcut::parse(s).map(|k| (k.key, k.ctrl, k.shift));
        assert_eq!(parse("Ctrl+Shift+N"), Some((0x4E, true, true)));
        assert_eq!(parse("Ctrl++"), Some((0xBB, true, false)));
        assert_eq!(parse("F11"), Some((0x7A, false, false)));
        assert_eq!(parse(""), None);
        assert_eq!(parse("Ctrl+Left"), None);
    }

    #[test]
    fn no_id_is_used_twice_in_the_main_menu() {
        let mut ids: Vec<i32> = ITEMS.iter().map(|i| i.0).filter(|i| *i != 0).collect();
        ids.extend([WORKSPACES_ITEM, DEVICES_ITEM, UPDATE_ITEM]);
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }
}
