//! Context menu for web content. Alloy-style browsers only get CEF's basic
//! menu (back/forward/reload/print/view source, editing commands), so the
//! everyday entries are added here.

use super::{agent, extension_hub, later, sync, tabs, window, with_state};
use crate::engine::read_string_list;
use crate::engine::{cef_str, from_userfree};
use cef::*;
use ferrite_core::extension_ui::Click;
use ferrite_core::i18n::{tf, tr};
use std::cell::RefCell;

const FIRST: i32 = 26500; // MENU_ID_USER_FIRST
const OPEN_LINK_TAB: i32 = FIRST;
const OPEN_LINK_WINDOW: i32 = FIRST + 1;
const OPEN_LINK_PRIVATE: i32 = FIRST + 2;
const COPY_LINK: i32 = FIRST + 3;
const OPEN_IMAGE_TAB: i32 = FIRST + 4;
const SAVE_IMAGE: i32 = FIRST + 5;
const COPY_IMAGE_URL: i32 = FIRST + 6;
const SEARCH_SELECTION: i32 = FIRST + 7;
const SAVE_LINK: i32 = FIRST + 8;
const INSPECT: i32 = FIRST + 9;
const ASK_AGENT: i32 = FIRST + 10;
/// The entries of Chrome extensions, at most this many.
const FIRST_OF_EXTENSIONS: i32 = FIRST + 100;
const MOST_OF_EXTENSIONS: usize = 1500;
const ADD_WORD: i32 = FIRST + 11;
/// Spelling suggestions: this and the following ids.
const SUGGESTION: i32 = FIRST + 20;
const SUGGESTIONS: usize = 5;
const NO_SUGGESTIONS: i32 = SUGGESTION + SUGGESTIONS as i32;

const SEND_MENU: i32 = FIRST + 39;
/// The devices of "Send to device": this and the following ids.
const SEND_TO: i32 = FIRST + 40;

thread_local! {
    /// The devices in the open menu.
    static DEVICES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// What the extensions' entries in the open menu stand for.
    static CHOICES: RefCell<Vec<(String, serde_json::Value)>> = const { RefCell::new(Vec::new()) };
    // The X11/Wayland clipboard is owned by the process that set it; keep
    // the handle alive so pasting into other apps keeps working.
    static CLIPBOARD: RefCell<Option<arboard::Clipboard>> = const { RefCell::new(None) };
}

pub fn copy_text(text: &str) {
    CLIPBOARD.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            *c = arboard::Clipboard::new().ok();
        }
        match c.as_mut().map(|c| c.set_text(text.to_string())) {
            Some(Ok(())) => {}
            other => tracing::warn!("clipboard write failed: {:?}", other.map(|r| r.err())),
        }
    });
}

/// Empty the clipboard if it still holds exactly `text` (used for 2FA codes).
pub fn clear_text_if(text: &str) {
    CLIPBOARD.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(cb) = c.as_mut() {
            if cb.get_text().is_ok_and(|t| t == text) {
                let _ = cb.clear();
            }
        }
    });
}

pub fn make_handler() -> ContextMenuHandler {
    ContentContextMenu::new()
}

/// Links and images from a page may only open as ordinary web URLs (never
/// ferrite://, javascript:, data: or other schemes).
fn is_web_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "ftp"))
}

fn suggestions(params: &ContextMenuParams) -> Vec<String> {
    let mut list = CefStringList::new();
    params.dictionary_suggestions(Some(&mut list));
    let mut words = read_string_list(&mut list);
    words.truncate(SUGGESTIONS);
    words
}

/// Separators left at the edges or next to each other (hidden entries do not
/// count: CEF keeps some between its own separators).
fn tidy_separators(model: &mut MenuModel) {
    let mut separator_before = true;
    let mut last_separator = None;
    let mut i = 0;
    while i < model.count() {
        let separator = model.type_at(i) == MenuItemType::SEPARATOR;
        if separator && separator_before {
            model.remove_at(i);
            continue;
        }
        if separator || model.is_visible_at(i) != 0 {
            separator_before = separator;
            last_separator = separator.then_some(i);
        }
        i += 1;
    }
    if let Some(i) = last_separator {
        model.remove_at(i);
    }
}

/// Spelling goes first, in place of CEF's own entries further down. Words are
/// not added to the dictionary from private or AI windows: it is on disk.
fn spelling(params: &ContextMenuParams, model: &mut MenuModel, may_add: bool) {
    use sys::cef_menu_id_t as id;
    let theirs = [
        id::MENU_ID_SPELLCHECK_SUGGESTION_0,
        id::MENU_ID_SPELLCHECK_SUGGESTION_1,
        id::MENU_ID_SPELLCHECK_SUGGESTION_2,
        id::MENU_ID_SPELLCHECK_SUGGESTION_3,
        id::MENU_ID_SPELLCHECK_SUGGESTION_4,
        id::MENU_ID_NO_SPELLING_SUGGESTIONS,
        id::MENU_ID_ADD_TO_DICTIONARY,
    ];
    for item in theirs {
        model.remove(item as i32);
    }
    if from_userfree(&params.misspelled_word()).is_empty() {
        return;
    }
    let mut at = 0;
    let words = suggestions(params);
    for (i, word) in words.iter().enumerate() {
        model.insert_item_at(
            at,
            SUGGESTION + i as i32,
            Some(&cef_str(&word.replace('&', "&&"))),
        );
        at += 1;
    }
    if words.is_empty() {
        model.insert_item_at(
            at,
            NO_SUGGESTIONS,
            Some(&cef_str(tr("No spelling suggestions"))),
        );
        model.set_enabled(NO_SUGGESTIONS, 0);
        at += 1;
    }
    if may_add {
        model.insert_item_at(at, ADD_WORD, Some(&cef_str(tr("Add to dictionary"))));
        at += 1;
    }
    model.insert_separator_at(at);
}

fn short(text: &str) -> String {
    let t: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 32 {
        format!("{}…", t.chars().take(32).collect::<String>())
    } else {
        t
    }
}

/// What was clicked, as extensions are told.
fn click_of(params: &ContextMenuParams) -> Click {
    let some = |t: String| Some(t).filter(|t| !t.is_empty());
    let media = match params.media_type() {
        ContextMenuMediaType::IMAGE => Some("image"),
        ContextMenuMediaType::VIDEO => Some("video"),
        ContextMenuMediaType::AUDIO => Some("audio"),
        _ => None,
    };
    let page = from_userfree(&params.page_url());
    Click {
        frame: some(from_userfree(&params.frame_url())).filter(|f| *f != page),
        page,
        link: some(from_userfree(&params.link_url())),
        source: media.and_then(|_| some(from_userfree(&params.source_url()))),
        media,
        selection: from_userfree(&params.selection_text()),
        editable: params.is_editable() != 0,
    }
}

/// "Send to device", for a web page when there is a device to send it to.
fn add_devices(model: &mut MenuModel, browser_id: i32) {
    let targets = with_state(|s| {
        let tab = s.tabs.get(&s.tab_of_browser(browser_id)?)?;
        Some(sync::targets(s, tab.win, &tab.url))
    })
    .flatten()
    .unwrap_or_default();
    DEVICES.with(|d| d.replace(targets.iter().map(|(id, _)| id.clone()).collect()));
    if targets.is_empty() {
        return;
    }
    model.add_separator();
    if let Some(sub) = model.add_sub_menu(SEND_MENU, Some(&cef_str(tr("Send to device")))) {
        for (id, (_, name)) in (SEND_TO..).zip(&targets) {
            sub.add_item(id, Some(&cef_str(&name.replace('&', "&&"))));
        }
    }
}

/// Add the entries of extensions: one stands alone, several in a menu below.
fn add_extensions(model: &mut MenuModel, browser_id: i32, params: &ContextMenuParams) {
    let click = click_of(params);
    let sections = with_state(|s| extension_hub::sections(s, browser_id, &click));
    let mut choices = Vec::new();
    let mut separated = false;
    for section in sections.unwrap_or_default() {
        if choices.len() > MOST_OF_EXTENSIONS {
            break;
        }
        if !std::mem::replace(&mut separated, true) {
            model.add_separator();
        }
        if section.items.len() == 1 {
            extension_hub::add_items(model, &section, FIRST_OF_EXTENSIONS, &mut choices);
            continue;
        }
        let id = FIRST_OF_EXTENSIONS + choices.len() as i32;
        choices.push(Default::default());
        let name = cef_str(&section.name.replace('&', "&&"));
        if let Some(mut sub) = model.add_sub_menu(id, Some(&name)) {
            extension_hub::add_items(&mut sub, &section, FIRST_OF_EXTENSIONS, &mut choices);
        }
    }
    CHOICES.with(|c| c.replace(choices));
}

wrap_context_menu_handler! {
    struct ContentContextMenu;

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            let (Some(params), Some(model)) = (params, model) else { return };
            if params.is_editable() != 0 {
                let id = browser.as_ref().map(|b| b.identifier()).unwrap_or(-1);
                let may_add = with_state(|s| s.win_of_browser(id).is_some_and(|w| !s.is_ephemeral(w)));
                spelling(params, model, may_add.unwrap_or(false));
            }
            let link = from_userfree(&params.link_url());
            let selection = from_userfree(&params.selection_text());
            let is_image = params.media_type() == ContextMenuMediaType::IMAGE;
            let browser_id = browser.map(|b| b.identifier()).unwrap_or(-1);
            let mut index = 0;
            let mut insert = |id: i32, label: &str| {
                model.insert_item_at(index, id, Some(&cef_str(label)));
                index += 1;
            };
            if is_web_url(&link) {
                insert(OPEN_LINK_TAB, tr("Open link in new tab"));
                insert(OPEN_LINK_WINDOW, tr("Open link in new window"));
                insert(OPEN_LINK_PRIVATE, tr("Open link in private window"));
                insert(SAVE_LINK, tr("Save link as…"));
                insert(COPY_LINK, tr("Copy link address"));
            }
            if is_image && is_web_url(&from_userfree(&params.source_url())) {
                insert(OPEN_IMAGE_TAB, tr("Open image in new tab"));
                insert(SAVE_IMAGE, tr("Save image as…"));
                insert(COPY_IMAGE_URL, tr("Copy image address"));
            }
            if !selection.trim().is_empty() && params.is_editable() == 0 {
                insert(SEARCH_SELECTION, &tf("Search the web for “{text}”", &[("text", &short(&selection))]));
                if with_state(|s| agent::offered_to(s, browser_id)).unwrap_or(false) {
                    insert(ASK_AGENT, &tf("Ask the agent about “{text}”", &[("text", &short(&selection))]));
                }
            }
            if index > 0 && model.count() > index {
                model.insert_separator_at(index);
            }
            add_devices(model, browser_id);
            add_extensions(model, browser_id, params);
            // Removed entries can leave CEF's own separators behind.
            tidy_separators(model);
            model.add_separator();
            model.add_item(INSPECT, Some(&cef_str(tr("Inspect"))));
        }

        fn on_context_menu_command(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            command_id: ::std::os::raw::c_int,
            _event_flags: EventFlags,
        ) -> ::std::os::raw::c_int {
            let (Some(browser), Some(params)) = (browser, params) else { return 0 };
            let browser_id = browser.identifier();
            let link = from_userfree(&params.link_url());
            let src = from_userfree(&params.source_url());
            let selection = from_userfree(&params.selection_text());
            let (x, y) = (params.xcoord(), params.ycoord());
            let needs_web = matches!(command_id, OPEN_LINK_TAB | OPEN_LINK_WINDOW | OPEN_LINK_PRIVATE | COPY_LINK | SAVE_LINK | OPEN_IMAGE_TAB | SAVE_IMAGE | COPY_IMAGE_URL);
            let target = if matches!(command_id, OPEN_IMAGE_TAB | SAVE_IMAGE | COPY_IMAGE_URL) { &src } else { &link };
            if needs_web && !is_web_url(target) {
                return 1;
            }
            match command_id {
                ADD_WORD => {
                    if let Some(host) = browser.host() {
                        host.add_word_to_dictionary(Some(&cef_str(&from_userfree(&params.misspelled_word()))));
                    }
                }
                n if (SUGGESTION..NO_SUGGESTIONS).contains(&n) => {
                    let word = suggestions(params).into_iter().nth((n - SUGGESTION) as usize);
                    if let (Some(host), Some(word)) = (browser.host(), word) {
                        host.replace_misspelling(Some(&cef_str(&word)));
                    }
                }
                OPEN_LINK_TAB | OPEN_IMAGE_TAB => {
                    let url = if command_id == OPEN_LINK_TAB { link } else { src };
                    later(move |s| {
                        let Some(opener) = s.tab_of_browser(browser_id) else { return };
                        let Some(win) = s.tabs.get(&opener).map(|t| t.win) else { return };
                        tabs::new_tab(s, win, &url, tabs::NewTab { background: true, opener: Some(opener), ..Default::default() });
                    });
                }
                OPEN_LINK_WINDOW | OPEN_LINK_PRIVATE => {
                    let private_req = command_id == OPEN_LINK_PRIVATE;
                    later(move |s| {
                        let private = private_req
                            || s.win_of_browser(browser_id).is_some_and(|w| s.is_private(w));
                        // The same logins as the page the link is on.
                        let workspace = window::workspace_of(s, s.tab_of_browser(browser_id));
                        window::open_window(s, window::WindowInit { private, workspace, ..window::WindowInit::normal(vec![link]) });
                    });
                }
                COPY_LINK => copy_text(&link),
                COPY_IMAGE_URL => copy_text(&src),
                SAVE_LINK | SAVE_IMAGE => {
                    let url = if command_id == SAVE_LINK { link } else { src };
                    if let Some(host) = browser.host() {
                        host.start_download(Some(&cef_str(&url)));
                    }
                }
                SEARCH_SELECTION => {
                    later(move |s| {
                        let Some(opener) = s.tab_of_browser(browser_id) else { return };
                        let Some(win) = s.tabs.get(&opener).map(|t| t.win) else { return };
                        let url = s.resolve_input(&format!("?{}", selection.trim()));
                        tabs::new_tab(s, win, &url, tabs::NewTab { opener: Some(opener), ..Default::default() });
                    });
                }
                ASK_AGENT => {
                    later(move |s| {
                        if let Some(win) = s.win_of_browser(browser_id) {
                            agent::open(s, win);
                        }
                    });
                }
                INSPECT => {
                    if let Some(host) = browser.host() {
                        let point = Point { x, y };
                        host.show_dev_tools(Some(&WindowInfo::default()), None, None, Some(&point));
                    }
                }
                id if (SEND_TO..SEND_TO + sync::MOST_TARGETS as i32).contains(&id) => {
                    let index = usize::try_from(id - SEND_TO).ok();
                    let Some(to) = DEVICES.with(|d| d.borrow().get(index?).cloned()) else { return 0 };
                    later(move |s| {
                        if let Some(tab) = s.tab_of_browser(browser_id) {
                            sync::send_tab(s, tab, &to);
                        }
                    });
                }
                id if id >= FIRST_OF_EXTENSIONS => {
                    let index = usize::try_from(id - FIRST_OF_EXTENSIONS).ok();
                    let choice = CHOICES.with(|c| c.borrow().get(index?).cloned());
                    let Some((extension, item)) = choice else { return 0 };
                    let click = click_of(params);
                    later(move |s| {
                        let tab = s.tab_of_browser(browser_id);
                        extension_hub::chosen(s, tab, &extension, item, Some(click));
                    });
                }
                _ => return 0,
            }
            1
        }
    }
}
