//! The main ("⋮") menu, drawn natively by CEF Views.

use super::extension_hub;
use super::{commands, later, WinId};
use crate::engine::cef_str;
use cef::*;
use ferrite_core::commands::Command;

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

/// Menu id of the window with the extensions (only where they run).
const EXTENSIONS_ITEM: i32 = 20;

/// Menu id of the AI agent's panel (only where there is an agent).
const AGENT_ITEM: i32 = 19;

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
            Some(&cef_str(&format!("Update available: {}", u.version))),
        );
        model.add_separator();
    }
    for (id, label, _) in ITEMS {
        if *id == 0 {
            model.add_separator();
        } else if match *id {
            AGENT_ITEM => super::agent::offered(w.private, w.ai.is_some()),
            EXTENSIONS_ITEM => super::extensions::offered(w.private, w.ai.is_some()),
            _ => true,
        } {
            model.add_item(*id, Some(&cef_str(label)));
        }
    }
    if s.settings.show_bookmarks_bar {
        model.set_label(7, Some(&cef_str("Hide bookmarks bar\tCtrl+Shift+B")));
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
            if command_id == UPDATE_ITEM {
                if let Some(url) = self.update_url.clone() {
                    let win = self.win;
                    later(move |s| {
                        super::tabs::new_tab(s, win, &url, super::tabs::NewTab::foreground());
                    });
                }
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
            format!("{name} (off)")
        };
        model.add_item(id, Some(&cef_str(&label)));
        model.set_enabled(id, e.enabled as i32);
    }
    if !list.is_empty() {
        model.add_separator();
        if let Some(sub) = model.add_sub_menu(PIN_MENU, Some(&cef_str("Show in toolbar"))) {
            for (id, e) in (FIRST_PIN..).zip(list) {
                sub.add_check_item(id, Some(&cef_str(&e.name.replace('&', "&&"))));
                sub.set_checked(id, extension_hub::is_shown(s, &e.id) as i32);
            }
        }
    }
    model.add_item(MANAGE_ITEM, Some(&cef_str("Manage extensions")));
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
    model.add_item(OPTIONS_ITEM, Some(&cef_str("Options")));
    model.set_enabled(OPTIONS_ITEM, options as i32);
    model.add_item(HIDE_ITEM, Some(&cef_str("Hide from toolbar")));
    model.add_separator();
    model.add_item(MANAGE_ITEM, Some(&cef_str("Manage extensions")));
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
    let mut delegate = TabMenuDelegate::new(win, tab);
    let Some(mut model) = menu_model_create(Some(&mut delegate)) else {
        return;
    };
    for (id, label) in TAB_ITEMS {
        if *id == 0 {
            model.add_separator();
        } else {
            let label = if *id == 103 && pinned {
                "Unpin tab"
            } else {
                label
            };
            model.add_item(*id, Some(&cef_str(label)));
        }
    }
    model.set_enabled(107, (!w.closed_tabs.is_empty()) as i32);
    // "Let AI control this tab" only while AI control is on and the tab can
    // be handed over; a controlled tab offers to take it back.
    // The agent of the panel has an item of its own.
    let agent = agent_of(s, win, tab);
    if let Some(controlled) = super::mcp::menu_state(s, agent, tab) {
        model.add_separator();
        let label = if controlled {
            "Take back control from the agent"
        } else {
            "Let the agent control this tab"
        };
        model.add_item(109, Some(&cef_str(label)));
    }
    if let Some(controlled) = super::mcp::menu_state(s, super::mcp::Who::Client, tab) {
        model.add_separator();
        let label = if controlled {
            "Take back control from AI"
        } else {
            "Let AI control this tab"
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

fn tab_menu_command(s: &mut super::State, win: WinId, tab: super::TabId, id: i32) {
    use super::tabs;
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
    }

    impl MenuModelDelegate {
        fn execute_command(&self, _menu_model: Option<&mut MenuModel>, command_id: ::std::os::raw::c_int, _event_flags: EventFlags) {
            let (win, tab) = (self.win, self.tab);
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
    model.add_item(201, Some(&cef_str(&format!("{count} blocked on {site}"))));
    model.set_enabled(201, 0);
    model.add_separator();
    let label = if off {
        "Turn on blocking on this site"
    } else {
        "Turn off blocking on this site"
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
