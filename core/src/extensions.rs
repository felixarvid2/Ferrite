//! Chrome extensions: what Ferrite needs to know about the installed ones.
//!
//! Chromium installs, runs and updates them. This reads its
//! `extensions.settings` preference and the extensions' own manifests.

use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use url::Url;

/// Where Chromium got an extension from (`extensions::mojom::ManifestLocation`).
/// The others are parts of Chromium itself or come from a system policy.
const USER_LOCATIONS: &[i64] = &[
    1, // the Chrome Web Store
    4, // "Load unpacked"
    8, // --load-extension
];

/// Largest manifest or message file that is read.
const MAX_FILE: u64 = 1024 * 1024;
const MAX_NAME: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extension {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Page of the toolbar button, relative to the extension.
    pub popup: Option<String>,
    /// Settings page, relative to the extension.
    pub options: Option<String>,
}

/// Is this an extension's id (32 letters a-p)?
pub fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// The user's extensions, sorted by name. `settings` is Chromium's
/// `extensions.settings`; `dir` is where it keeps installed extensions.
pub fn installed(settings: &Value, dir: &Path) -> Vec<Extension> {
    let mut list: Vec<Extension> = settings
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, _)| is_id(id))
        .filter_map(|(id, entry)| read(id, entry, dir))
        .collect();
    list.sort_by_key(|e| (e.name.to_lowercase(), e.id.clone()));
    list
}

fn read(id: &str, entry: &Value, dir: &Path) -> Option<Extension> {
    if !USER_LOCATIONS.contains(&entry.get("location")?.as_i64()?) {
        return None;
    }
    // An absolute path for unpacked ones, else relative to `dir`.
    let root = dir.join(entry.get("path")?.as_str()?);
    let manifest = read_json(&root.join("manifest.json"))?;
    if manifest.get("theme").is_some() || manifest.get("app").is_some() {
        return None;
    }
    let page = |v: Option<&Value>| v.and_then(Value::as_str).and_then(page_path);
    let action = ["action", "browser_action", "page_action"]
        .iter()
        .find_map(|k| manifest.get(k));
    let options = manifest
        .get("options_ui")
        .and_then(|o| o.get("page"))
        .or_else(|| manifest.get("options_page"));
    Some(Extension {
        id: id.to_string(),
        name: name(&manifest, &root).unwrap_or_else(|| id.to_string()),
        enabled: is_enabled(entry),
        popup: page(action.and_then(|a| a.get("default_popup"))),
        options: page(options),
    })
}

/// Chromium lists why an extension is off: a list, or a number of flags.
fn is_enabled(entry: &Value) -> bool {
    match entry.get("disable_reasons") {
        Some(Value::Array(reasons)) => reasons.is_empty(),
        Some(Value::Number(flags)) => flags.as_i64() == Some(0),
        _ => true,
    }
}

/// A page inside the extension, as a path without a leading slash.
fn page_path(page: &str) -> Option<String> {
    let page = page.trim_start_matches('/');
    let bad = page.is_empty() || page.contains(':') || page.contains('\\');
    (!bad).then(|| page.to_string())
}

fn read_json(path: &Path) -> Option<Value> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

fn name(manifest: &Value, root: &Path) -> Option<String> {
    let raw = manifest.get("name")?.as_str()?;
    let name = match raw
        .strip_prefix("__MSG_")
        .and_then(|k| k.strip_suffix("__"))
    {
        None => raw.to_string(),
        Some(key) => message(manifest, root, key)?,
    };
    // It is shown in a menu, where a tab starts the shortcut and & a mnemonic.
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_NAME)
        .collect();
    let name = name.trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// A text from the extension's default language.
fn message(manifest: &Value, root: &Path, key: &str) -> Option<String> {
    let locale = Path::new(manifest.get("default_locale")?.as_str()?);
    let mut parts = locale.components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return None;
    }
    let file: PathBuf = [root, Path::new("_locales"), locale]
        .iter()
        .collect::<PathBuf>()
        .join("messages.json");
    read_json(&file)?
        .as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .and_then(|(_, v)| v.get("message")?.as_str().map(str::to_string))
}

/// The address of one of the extension's own pages.
pub fn page_url(id: &str, page: &str) -> String {
    format!("chrome-extension://{id}/{page}")
}

/// Is `url` a page of the extension `id`?
pub fn is_page_of(url: &str, id: &str) -> bool {
    Url::parse(url).is_ok_and(|u| u.scheme() == "chrome-extension" && u.host_str() == Some(id))
}

/// May the extension `id` open `url` in a tab? Web pages and its own pages.
pub fn may_open(url: &str, id: &str) -> bool {
    is_page_of(url, id)
        || Url::parse(url)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "eimadpbcbfnmbkopoojfekhnkhdbieeh";
    const B: &str = "ddkjiahejlhfcafbddmgiahcphecmpfh";

    fn write(dir: &Path, path: &str, value: Value) {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, format!("\u{feff}{value}")).unwrap();
    }

    #[test]
    fn lists_what_the_user_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write(
            dir,
            "a/1_0/manifest.json",
            json!({"name": "Dark\tReader", "action": {"default_popup": "/ui/popup.html"},
                   "options_ui": {"page": "ui/options.html"}}),
        );
        write(
            dir,
            "b/manifest.json",
            json!({"name": "__MSG_appName__", "default_locale": "en", "options_page": "o.html"}),
        );
        write(
            dir,
            "b/_locales/en/messages.json",
            json!({"appname": {"message": "Blocker"}}),
        );
        write(
            dir,
            "theme/manifest.json",
            json!({"name": "T", "theme": {}}),
        );
        let outside = dir.join("b");
        let settings = json!({
            A: {"location": 1, "path": "a/1_0", "disable_reasons": []},
            B: {"location": 4, "path": outside, "disable_reasons": [1]},
            // Chromium's own, a theme, one that is gone, no id.
            "mhjfbmdgcfjbbpaeojofohoefgiehjai": {"location": 5, "path": "a/1_0"},
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa": {"location": 1, "path": "theme"},
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb": {"location": 1, "path": "gone"},
            "x": {"location": 1, "path": "a/1_0"},
        });
        let list = installed(&settings, dir);
        assert_eq!(
            list,
            [
                Extension {
                    id: B.into(),
                    name: "Blocker".into(),
                    enabled: false,
                    popup: None,
                    options: Some("o.html".into()),
                },
                Extension {
                    id: A.into(),
                    name: "Dark Reader".into(),
                    enabled: true,
                    popup: Some("ui/popup.html".into()),
                    options: Some("ui/options.html".into()),
                },
            ]
        );
        assert!(installed(&Value::Null, dir).is_empty());
    }

    #[test]
    fn odd_manifests() {
        assert!(is_enabled(&json!({"disable_reasons": 0})));
        assert!(!is_enabled(&json!({"disable_reasons": 8})));
        assert_eq!(page_path("javascript:alert(1)"), None);
        assert_eq!(page_path("https://a.example/"), None);
        assert_eq!(page_path("//"), None);
        let up = json!({"default_locale": "../.."});
        assert_eq!(message(&up, Path::new("/"), "x"), None);
    }

    #[test]
    fn what_an_extension_may_open() {
        assert!(may_open("https://a.example/x", A));
        assert!(may_open(&page_url(A, "o.html"), A));
        for bad in [
            &page_url(B, "o.html"),
            "ferrite://settings/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "chrome://settings",
            "about:blank",
            "",
        ] {
            assert!(!may_open(bad, A), "{bad}");
        }
        assert!(!is_page_of("https://eimadpbcbfnmbkopoojfekhnkhdbieeh/", A));
    }
}
