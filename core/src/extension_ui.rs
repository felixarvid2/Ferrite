//! What Chrome extensions show outside pages: their button in the toolbar and
//! their entries in the page's context menu.
//!
//! Chromium keeps this for its own windows, which Ferrite does not have. So the
//! extension's calls are passed on (see `app/src/browser/extension_hub.rs`) and
//! kept here. All of it comes from extensions: sizes are limited.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use url::Url;

const MAX_TEXT: usize = 200;
/// An icon is a `data:` address with a small picture.
const MAX_ICON: usize = 96 * 1024;
const MAX_ITEMS: usize = 200;
const MAX_PATTERNS: usize = 100;
const MAX_TABS: usize = 1000;

fn cut(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

// ------------------------------------------------------- the button --------

/// What an extension has set for its button; `None` where it has not.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub badge: Option<String>,
    pub color: Option<[u8; 3]>,
    pub title: Option<String>,
    /// Page of the popup; empty = no popup, a click goes to the extension.
    pub popup: Option<String>,
    pub icon: Option<String>,
    pub enabled: Option<bool>,
}

impl Look {
    /// Take over what `set` holds. Null means "as before it was set".
    fn apply(&mut self, set: &Value) {
        let text = |v: &Value, max| v.as_str().map(|t| cut(t, max));
        if let Some(v) = set.get("badge") {
            self.badge = text(v, 8);
        }
        if let Some(v) = set.get("color") {
            self.color = v.as_array().and_then(|c| {
                let part = |i: usize| u8::try_from(c.get(i)?.as_u64()?).ok();
                Some([part(0)?, part(1)?, part(2)?])
            });
        }
        if let Some(v) = set.get("title") {
            self.title = text(v, MAX_TEXT);
        }
        if let Some(v) = set.get("popup") {
            self.popup = text(v, 2000);
        }
        if let Some(v) = set.get("icon") {
            self.icon = v
                .as_str()
                .filter(|i| i.len() <= MAX_ICON && i.starts_with("data:image/"))
                .map(str::to_string);
        }
        if let Some(v) = set.get("enabled") {
            self.enabled = v.as_bool();
        }
    }

    fn or(&self, base: &Look) -> Look {
        Look {
            badge: self.badge.clone().or_else(|| base.badge.clone()),
            color: self.color.or(base.color),
            title: self.title.clone().or_else(|| base.title.clone()),
            popup: self.popup.clone().or_else(|| base.popup.clone()),
            icon: self.icon.clone().or_else(|| base.icon.clone()),
            enabled: self.enabled.or(base.enabled),
        }
    }
}

/// The button of one extension: for all tabs, and what differs in some.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Button {
    all: Look,
    tabs: HashMap<i64, Look>,
}

impl Button {
    /// Returns whether anything changed.
    pub fn apply(&mut self, tab: Option<i64>, set: &Value) -> bool {
        let look = match tab {
            None => &mut self.all,
            Some(tab) => {
                if self.tabs.len() >= MAX_TABS && !self.tabs.contains_key(&tab) {
                    return false;
                }
                self.tabs.entry(tab).or_default()
            }
        };
        let before = look.clone();
        look.apply(set);
        *look != before
    }

    pub fn look(&self, tab: Option<i64>) -> Look {
        match tab.and_then(|t| self.tabs.get(&t)) {
            Some(own) => own.or(&self.all),
            None => self.all.clone(),
        }
    }

    /// The tab went to another page or closed: what was set for it is gone.
    pub fn forget_tab(&mut self, tab: i64) -> bool {
        self.tabs.remove(&tab).is_some()
    }
}

// ----------------------------------------------------- the context menu ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Normal,
    Checkbox,
    Radio,
    Separator,
}

/// Numbers and texts are different ids to extensions, so the JSON is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: Value,
    #[serde(default)]
    pub parent: Option<Value>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: Kind,
    pub contexts: Vec<String>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub pages: Vec<String>,
    #[serde(default)]
    pub targets: Vec<String>,
}

fn is_item_id(v: &Value) -> bool {
    v.as_i64().is_some() || v.as_str().is_some_and(|t| t.len() <= 500)
}

/// What was clicked in the page.
#[derive(Debug, Clone, Default)]
pub struct Click {
    pub page: String,
    pub frame: Option<String>,
    pub link: Option<String>,
    /// Address of the picture, film or sound.
    pub source: Option<String>,
    /// "image", "video" or "audio".
    pub media: Option<&'static str>,
    pub selection: String,
    pub editable: bool,
}

impl Click {
    /// Chrome's contexts for this place. "page" is what is left.
    fn contexts(&self) -> Vec<&'static str> {
        let mut list = Vec::new();
        if self.link.is_some() {
            list.push("link");
        }
        list.extend(self.media);
        if self.editable {
            list.push("editable");
        }
        if !self.selection.trim().is_empty() {
            list.push("selection");
        }
        if list.is_empty() {
            list.push("page");
        }
        if self.frame.is_some() {
            list.push("frame");
        }
        list
    }
}

/// An entry as it is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub id: Value,
    pub title: String,
    pub kind: Kind,
    pub enabled: bool,
    pub checked: bool,
    pub children: Vec<Shown>,
}

/// The entries of one extension, in the order they were made.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Menu {
    items: Vec<Item>,
}

impl Menu {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// `props` are those of `chrome.contextMenus.create`, with an id.
    pub fn create(&mut self, props: &Value) -> bool {
        let Some(id) = props.get("id").filter(|v| is_item_id(v)) else {
            return false;
        };
        if self.items.len() >= MAX_ITEMS && self.find(id).is_none() {
            return false;
        }
        let mut item = Item {
            id: id.clone(),
            parent: None,
            title: String::new(),
            kind: Kind::Normal,
            contexts: vec!["page".into()],
            disabled: false,
            hidden: false,
            checked: false,
            pages: Vec::new(),
            targets: Vec::new(),
        };
        if let Some(parent) = props.get("parentId").and_then(|p| self.find(p)) {
            // As in Chrome: a child is shown where its parent is.
            item.contexts = parent.contexts.clone();
        }
        self.set(&mut item, props);
        match self.items.iter_mut().find(|i| i.id == *id) {
            Some(old) => *old = item,
            None => self.items.push(item),
        }
        true
    }

    pub fn update(&mut self, id: &Value, props: &Value) -> bool {
        let Some(mut item) = self.find(id).cloned() else {
            return false;
        };
        self.set(&mut item, props);
        if let Some(old) = self.items.iter_mut().find(|i| i.id == *id) {
            *old = item;
        }
        true
    }

    fn set(&self, item: &mut Item, props: &Value) {
        let flag = |k: &str| props.get(k).and_then(Value::as_bool);
        let list = |k: &str| {
            let list = props.get(k)?.as_array()?;
            let texts = list.iter().filter_map(Value::as_str);
            Some(
                texts
                    .map(|t| cut(t, 500))
                    .take(MAX_PATTERNS)
                    .collect::<Vec<_>>(),
            )
        };
        if let Some(parent) = props.get("parentId") {
            if self.find(parent).is_some() && !self.is_below(parent, &item.id) {
                item.parent = Some(parent.clone());
            }
        }
        if let Some(title) = props.get("title").and_then(Value::as_str) {
            item.title = cut(title, MAX_TEXT);
        }
        match props.get("type").and_then(Value::as_str) {
            Some("checkbox") => item.kind = Kind::Checkbox,
            Some("radio") => item.kind = Kind::Radio,
            Some("separator") => item.kind = Kind::Separator,
            Some(_) => item.kind = Kind::Normal,
            None => {}
        }
        if let Some(on) = flag("enabled") {
            item.disabled = !on;
        }
        if let Some(on) = flag("visible") {
            item.hidden = !on;
        }
        if let Some(on) = flag("checked") {
            item.checked = on;
        }
        if let Some(contexts) = list("contexts") {
            item.contexts = contexts;
        }
        if let Some(patterns) = list("documentUrlPatterns") {
            item.pages = patterns;
        }
        if let Some(patterns) = list("targetUrlPatterns") {
            item.targets = patterns;
        }
    }

    /// Removes the entry and everything below it.
    pub fn remove(&mut self, id: &Value) -> bool {
        let gone: Vec<Value> = self
            .items
            .iter()
            .filter(|i| i.id == *id || self.is_below(&i.id, id))
            .map(|i| i.id.clone())
            .collect();
        self.items.retain(|i| !gone.contains(&i.id));
        !gone.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn parent(&self, id: &Value) -> Option<&Value> {
        self.find(id)?.parent.as_ref()
    }

    pub fn has(&self, id: &Value) -> bool {
        self.find(id).is_some()
    }

    fn find(&self, id: &Value) -> Option<&Item> {
        self.items.iter().find(|i| i.id == *id)
    }

    /// Is `id` somewhere below `top`? (Itself does not count.)
    fn is_below(&self, id: &Value, top: &Value) -> bool {
        let mut at = self.find(id);
        for _ in 0..=self.items.len() {
            let Some(parent) = at.and_then(|i| i.parent.as_ref()) else {
                return false;
            };
            if parent == top {
                return true;
            }
            at = self.find(parent);
        }
        true // a loop
    }

    /// The entries for a click in a page.
    pub fn for_click(&self, click: &Click) -> Vec<Shown> {
        let contexts = click.contexts();
        let page = click.frame.as_deref().unwrap_or(&click.page);
        let targets: Vec<&str> = [&click.link, &click.source]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        let fits = |i: &Item| {
            let here = i
                .contexts
                .iter()
                .any(|c| c == "all" || contexts.contains(&c.as_str()));
            here && (i.pages.is_empty() || i.pages.iter().any(|p| matches(p, page)))
                && (i.targets.is_empty()
                    || i.targets
                        .iter()
                        .any(|p| targets.iter().any(|t| matches(p, t))))
        };
        self.shown(None, &fits, click.selection.trim(), 0)
    }

    /// The entries for the button in the toolbar.
    pub fn for_button(&self) -> Vec<Shown> {
        let on_button = ["all", "action", "browser_action", "page_action"];
        let fits = |i: &Item| i.contexts.iter().any(|c| on_button.contains(&c.as_str()));
        self.shown(None, &fits, "", 0)
    }

    fn shown(
        &self,
        parent: Option<&Value>,
        fits: &dyn Fn(&Item) -> bool,
        selection: &str,
        depth: usize,
    ) -> Vec<Shown> {
        if depth > 5 {
            return Vec::new();
        }
        let mut list: Vec<Shown> = self
            .items
            .iter()
            .filter(|i| i.parent.as_ref() == parent && !i.hidden && fits(i))
            .map(|i| Shown {
                id: i.id.clone(),
                title: title(&i.title, selection),
                kind: i.kind,
                enabled: !i.disabled,
                checked: i.checked,
                children: self.shown(Some(&i.id), fits, selection, depth + 1),
            })
            .collect();
        // No lines at the ends or after one another.
        list.dedup_by(|a, b| a.kind == Kind::Separator && b.kind == Kind::Separator);
        while list.last().is_some_and(|i| i.kind == Kind::Separator) {
            list.pop();
        }
        if list.first().is_some_and(|i| i.kind == Kind::Separator) {
            list.remove(0);
        }
        list
    }

    /// The entry was chosen: `(wasChecked, checked)` for those with a mark.
    pub fn choose(&mut self, id: &Value) -> Option<(bool, bool)> {
        let at = self.items.iter().position(|i| i.id == *id)?;
        let item = self.items.get(at)?;
        let was = item.checked;
        match item.kind {
            Kind::Checkbox => self.items.get_mut(at)?.checked = !was,
            Kind::Radio => {
                // Radio entries next to each other are one group.
                let parent = item.parent.clone();
                let near: Vec<usize> = (0..self.items.len())
                    .filter(|i| self.items[*i].parent == parent)
                    .collect();
                let own = near.iter().position(|i| *i == at)?;
                let radio = |n: &usize| self.items[near[*n]].kind == Kind::Radio;
                let from = (0..own).rev().take_while(radio).last().unwrap_or(own);
                let to = (own..near.len()).take_while(radio).last().unwrap_or(own);
                for i in near.get(from..=to)? {
                    self.items[*i].checked = *i == at;
                }
            }
            Kind::Normal | Kind::Separator => return None,
        }
        Some((was, self.items.get(at)?.checked))
    }
}

/// The menus of all extensions, kept from one start to the next as Chromium does
/// (a worker makes them once, when it is installed). A new version starts empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Menus(HashMap<String, Kept>);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    version: String,
    menu: Menu,
    /// Ferrite was there when this version made its menus, or has asked again.
    #[serde(default)]
    complete: bool,
}

impl Menus {
    pub fn load(path: &std::path::Path) -> Menus {
        let text = std::fs::read(path).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        crate::write_atomic(path, &serde_json::to_vec(self)?)
    }

    pub fn of(&self, extension: &str) -> Option<&Menu> {
        self.0.get(extension).map(|k| &k.menu)
    }

    pub fn of_mut(&mut self, extension: &str) -> Option<&mut Menu> {
        self.0.get_mut(extension).map(|k| &mut k.menu)
    }

    /// Returns whether it was not complete before.
    pub fn complete(&mut self, extension: &str) -> bool {
        let kept = self.0.get_mut(extension);
        kept.is_some_and(|k| !std::mem::replace(&mut k.complete, true))
    }

    /// Keep the menus of these extensions (id, version) and no others.
    pub fn keep<'a>(&mut self, list: impl Iterator<Item = (&'a str, &'a str)>) {
        let mut old = std::mem::take(&mut self.0);
        for (id, version) in list {
            let kept = old.remove(id).filter(|k| k.version == version);
            let kept = kept.unwrap_or_else(|| Kept {
                version: version.to_string(),
                ..Default::default()
            });
            self.0.insert(id.to_string(), kept);
        }
    }
}

/// `%s` stands for the selected text. Menus use & for a shortcut letter, as
/// extensions do, so it is left as it is.
fn title(title: &str, selection: &str) -> String {
    let mut short: String = selection
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('&', "&&");
    if short.chars().count() > 32 {
        short = short.chars().take(32).collect::<String>() + "…";
    }
    title.replace("%s", &short)
}

// ------------------------------------------------------- match patterns ----

/// Does the address fit one of Chrome's match patterns
/// (`https://*.example.com/path*`, `<all_urls>`)?
pub fn matches(pattern: &str, url: &str) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    let web = ["http", "https", "ws", "wss"].contains(&url.scheme());
    if pattern == "<all_urls>" {
        return web || ["file", "ftp"].contains(&url.scheme());
    }
    let Some((scheme, rest)) = pattern.split_once("://") else {
        return false;
    };
    let scheme_fits =
        scheme == url.scheme() || scheme == "*" && ["http", "https"].contains(&url.scheme());
    let Some(slash) = rest.find('/') else {
        return false;
    };
    let (host, path) = rest.split_at(slash);
    let (host, port) = match host.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => (h, Some(p)),
        _ => (host, None),
    };
    let own = url.host_str().unwrap_or("");
    let host_fits = match host.strip_prefix("*.") {
        Some(base) => own == base || own.strip_suffix(base).is_some_and(|r| r.ends_with('.')),
        None => host == "*" || host.eq_ignore_ascii_case(own),
    };
    let port_fits = match port {
        None | Some("*") => true,
        Some(p) => {
            url.port_or_known_default()
                .map(|n| n.to_string())
                .as_deref()
                == Some(p)
        }
    };
    let mut target = url.path().to_string();
    if let Some(query) = url.query() {
        target.push('?');
        target.push_str(query);
    }
    scheme_fits && host_fits && port_fits && glob(path, &target)
}

/// `*` stands for any text. Linear in both lengths for each star.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty(); // no star
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

// ------------------------------------------------- keyboard shortcuts ------

/// A shortcut that Chromium has given an extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    pub extension: String,
    pub command: String,
    pub key: i32,
    pub modifiers: u32,
}

/// Reads Chromium's preference `extensions.commands`: `"linux:Alt+Shift+D":
/// {"command_name": "toggle", "extension": "<id>"}`.
pub fn shortcuts(commands: &Value) -> Vec<Shortcut> {
    let list = commands.as_object().into_iter().flatten();
    list.filter_map(|(keys, v)| {
        let (platform, keys) = keys.split_once(':')?;
        if !["linux", "windows", "mac", "default"].contains(&platform) {
            return None;
        }
        let (key, modifiers) = keys_of(keys)?;
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let extension = text("extension").filter(|e| crate::extensions::is_id(e))?;
        Some(Shortcut {
            extension,
            command: text("command_name")?,
            key,
            modifiers,
        })
    })
    .take(200)
    .collect()
}

fn keys_of(text: &str) -> Option<(i32, u32)> {
    use crate::commands::{ALT, COMMAND, CONTROL, SHIFT};
    let (mut key, mut modifiers) = (None, 0);
    for part in text.split('+') {
        match part {
            "Ctrl" | "MacCtrl" => modifiers |= CONTROL,
            "Alt" => modifiers |= ALT,
            "Shift" => modifiers |= SHIFT,
            "Command" | "Search" => modifiers |= COMMAND,
            "Comma" => key = Some(0xBC),
            "Period" => key = Some(0xBE),
            "Space" => key = Some(0x20),
            "Tab" => key = Some(0x09),
            "PageUp" => key = Some(0x21),
            "PageDown" => key = Some(0x22),
            "End" => key = Some(0x23),
            "Home" => key = Some(0x24),
            "Left" => key = Some(0x25),
            "Up" => key = Some(0x26),
            "Right" => key = Some(0x27),
            "Down" => key = Some(0x28),
            "Insert" => key = Some(0x2D),
            "Delete" => key = Some(0x2E),
            _ => match part.as_bytes() {
                [c] if c.is_ascii_uppercase() || c.is_ascii_digit() => key = Some(i32::from(*c)),
                [b'F', n @ ..] => {
                    let n: i32 = std::str::from_utf8(n).ok()?.parse().ok()?;
                    key = (1..=12).contains(&n).then_some(0x6F + n);
                }
                _ => return None,
            },
        }
    }
    Some((key?, modifiers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn titles(list: &[Shown]) -> Vec<&str> {
        list.iter().map(|i| i.title.as_str()).collect()
    }

    #[test]
    fn a_tab_overrides_what_is_set_for_all() {
        let mut b = Button::default();
        assert!(b.apply(
            None,
            &json!({ "badge": "1", "title": "All", "color": [1, 2, 3] })
        ));
        assert!(b.apply(Some(7), &json!({ "badge": "9" })));
        assert!(!b.apply(Some(7), &json!({ "badge": "9" })));
        let look = b.look(Some(7));
        assert_eq!(
            (look.badge.as_deref(), look.title.as_deref()),
            (Some("9"), Some("All"))
        );
        assert_eq!(look.color, Some([1, 2, 3]));
        assert_eq!(b.look(Some(8)).badge.as_deref(), Some("1"));
        assert!(b.forget_tab(7) && !b.forget_tab(7));
        assert_eq!(b.look(Some(7)).badge.as_deref(), Some("1"));
        b.apply(None, &json!({ "badge": null }));
        assert_eq!(b.look(None).badge, None);
    }

    #[test]
    fn bad_looks_are_ignored() {
        let mut b = Button::default();
        b.apply(None, &json!({ "icon": "https://a.example/x.png", "color": [1, 2, 300], "badge": "123456789" }));
        let look = b.look(None);
        assert_eq!((look.icon, look.color), (None, None));
        assert_eq!(look.badge.as_deref(), Some("12345678"));
        b.apply(
            None,
            &json!({ "icon": format!("data:image/png;base64,{}", "A".repeat(MAX_ICON)) }),
        );
        assert_eq!(b.look(None).icon, None);
    }

    #[test]
    fn entries_are_shown_where_they_belong() {
        let mut m = Menu::default();
        m.create(&json!({ "id": "p", "title": "Page" }));
        m.create(&json!({ "id": "s", "title": "Find %s", "contexts": ["selection"] }));
        m.create(&json!({ "id": "l", "title": "Link", "contexts": ["link"], "targetUrlPatterns": ["*://*.example.com/*"] }));
        m.create(&json!({ "id": "i", "title": "Img", "contexts": ["image", "action"] }));
        m.create(&json!({ "id": "a", "title": "All", "contexts": ["all"], "documentUrlPatterns": ["https://a.example/*"] }));
        let page = "https://a.example/x".to_string();
        let at = |c: Click| Click {
            page: page.clone(),
            ..c
        };
        assert_eq!(titles(&m.for_click(&at(Click::default()))), ["Page", "All"]);
        let c = at(Click {
            selection: " a  & b ".into(),
            ..Default::default()
        });
        assert_eq!(titles(&m.for_click(&c)), ["Find a && b", "All"]);
        let c = at(Click {
            link: Some("http://www.example.com/".into()),
            ..Default::default()
        });
        assert_eq!(titles(&m.for_click(&c)), ["Link", "All"]);
        let c = Click {
            page: "https://b.example/".into(),
            media: Some("image"),
            source: Some("https://b.example/a.png".into()),
            ..Default::default()
        };
        assert_eq!(titles(&m.for_click(&c)), ["Img"]);
        assert_eq!(titles(&m.for_button()), ["Img", "All"]);
    }

    #[test]
    fn trees_updates_and_removal() {
        let mut m = Menu::default();
        m.create(&json!({ "id": 1, "title": "Top", "contexts": ["link"] }));
        m.create(&json!({ "id": 2, "parentId": 1, "title": "Child" }));
        m.create(&json!({ "id": 3, "parentId": 2, "title": "Grandchild" }));
        m.create(&json!({ "id": "1", "title": "Text id", "contexts": ["link"] }));
        // A loop is refused.
        m.update(&json!(1), &json!({ "parentId": 3, "title": "New" }));
        let link = Click {
            link: Some("https://a.example/".into()),
            ..Default::default()
        };
        let shown = m.for_click(&link);
        assert_eq!(titles(&shown), ["New", "Text id"]);
        assert_eq!(titles(&shown[0].children), ["Child"]);
        assert_eq!(titles(&shown[0].children[0].children), ["Grandchild"]);
        assert!(m.remove(&json!(2)));
        assert_eq!(m.for_click(&link)[0].children, []);
        assert!(!m.update(&json!(3), &json!({})));
        assert!(!m.create(&json!({ "title": "no id" })));
        let saved = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<Menu>(&saved).unwrap(), m);
        m.update(&json!(1), &json!({ "visible": false }));
        assert_eq!(titles(&m.for_click(&link)), ["Text id"]);
    }

    #[test]
    fn marks_and_lines() {
        let mut m = Menu::default();
        for (id, kind) in [
            ("s0", "separator"),
            ("r1", "radio"),
            ("r2", "radio"),
            ("s1", "separator"),
            ("s2", "separator"),
            ("r3", "radio"),
            ("c", "checkbox"),
            ("n", "normal"),
            ("s3", "separator"),
        ] {
            m.create(&json!({ "id": id, "type": kind, "title": id, "checked": id == "r1" || id == "r3" }));
        }
        let shown = m.for_click(&Click::default());
        assert_eq!(titles(&shown), ["r1", "r2", "s1", "r3", "c", "n"]);
        assert_eq!(m.choose(&json!("r2")), Some((false, true)));
        assert_eq!(m.choose(&json!("c")), Some((false, true)));
        assert_eq!(m.choose(&json!("c")), Some((true, false)));
        assert_eq!(m.choose(&json!("n")), None);
        assert_eq!(m.choose(&json!("missing")), None);
        let marked: Vec<String> = m
            .for_click(&Click::default())
            .into_iter()
            .filter(|i| i.checked)
            .map(|i| i.title)
            .collect();
        assert_eq!(marked, ["r2", "r3"]);
    }

    #[test]
    fn a_menu_has_an_end() {
        let mut m = Menu::default();
        for i in 0..500 {
            m.create(&json!({ "id": i, "title": "x".repeat(1000) }));
        }
        assert_eq!(m.items.len(), MAX_ITEMS);
        assert_eq!(m.items[0].title.len(), MAX_TEXT);
        assert!(m.create(&json!({ "id": 0, "title": "again" })));
    }

    #[test]
    fn menus_belong_to_a_version() {
        let mut all = Menus::default();
        all.keep([("a", "1"), ("b", "1")].into_iter());
        all.of_mut("a")
            .unwrap()
            .create(&json!({ "id": "x", "title": "X" }));
        all.of_mut("b")
            .unwrap()
            .create(&json!({ "id": "x", "title": "X" }));
        assert!(all.complete("b") && !all.complete("b") && !all.complete("none"));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("m.json");
        all.save(&file).unwrap();
        let mut read = Menus::load(&file);
        assert_eq!(read, all);
        read.keep([("a", "1"), ("b", "2")].into_iter());
        assert!(!read.of("a").unwrap().is_empty());
        assert!(read.of("b").unwrap().is_empty());
        assert!(read.complete("b"));
        assert_eq!(Menus::load(&dir.path().join("none")), Menus::default());
    }

    #[test]
    fn match_patterns() {
        for (pattern, url, fits) in [
            ("<all_urls>", "https://a.example/", true),
            ("<all_urls>", "ferrite://settings/", false),
            ("*://*/*", "http://a.example/x", true),
            ("*://*/*", "file:///etc/passwd", false),
            ("https://*.example.com/*", "https://example.com/", true),
            (
                "https://*.example.com/*",
                "https://a.b.example.com/x?y=1",
                true,
            ),
            ("https://*.example.com/*", "https://badexample.com/", false),
            ("https://*.example.com/*", "http://example.com/", false),
            ("https://example.com/a*c", "https://example.com/abbc", true),
            (
                "https://example.com/a*c",
                "https://example.com/abbcd",
                false,
            ),
            ("https://example.com/a", "https://example.com/a", true),
            ("https://example.com/a", "https://example.com/ab", false),
            ("http://localhost:8080/*", "http://localhost:8080/", true),
            ("http://localhost:8080/*", "http://localhost/", false),
            ("https://example.com", "https://example.com/", false),
            ("https://e.example/*?q=*", "https://e.example/s?q=1", true),
            ("nonsense", "https://example.com/", false),
        ] {
            assert_eq!(matches(pattern, url), fits, "{pattern} {url}");
        }
    }

    #[test]
    fn reads_chromiums_shortcuts() {
        use crate::commands::{ALT, CONTROL, SHIFT};
        let id = "eimadpbcbfnmbkopoojfekhnkhdbieeh";
        let v = json!({
            "linux:Alt+Shift+D": { "command_name": "toggle", "extension": id, "global": false },
            "linux:Ctrl+F12": { "command_name": "f", "extension": id },
            "linux:Ctrl+Comma": { "command_name": "c", "extension": id },
            "linux:MediaPlayPause": { "command_name": "m", "extension": id },
            "linux:Alt+X": { "command_name": "x", "extension": "nope" },
            "Alt+Y": 5
        });
        let mut list = shortcuts(&v);
        list.sort_by(|a, b| a.command.cmp(&b.command));
        let keys: Vec<_> = list
            .iter()
            .map(|s| (s.command.as_str(), s.key, s.modifiers))
            .collect();
        assert_eq!(
            keys,
            [
                ("c", 0xBC, CONTROL),
                ("f", 0x7B, CONTROL),
                ("toggle", 0x44, ALT | SHIFT)
            ]
        );
    }
}
