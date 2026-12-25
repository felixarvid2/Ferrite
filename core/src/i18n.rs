//! The interface in the user's language.
//!
//! English text is the key: `tr("New tab")` gives the Swedish text from
//! `resources/i18n/sv.json`, or the key itself. A test reads the sources and
//! fails when a text has no translation or a translation has no text.
//!
//! What an AI client reads (MCP tools and their errors), the log and the
//! command line stay in English.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// Values of the setting `language`, with their own names for themselves.
pub const LANGUAGES: [(&str, &str); 2] = [("en", "English"), ("sv", "Svenska")];

static SWEDISH: AtomicBool = AtomicBool::new(false);

/// Choose the language, once at start: `setting` is `system` or one of
/// [`LANGUAGES`], `locale` the system's (e.g. `sv-SE`).
pub fn init(setting: &str, locale: &str) {
    SWEDISH.store(resolve(setting, locale) == "sv", Ordering::Relaxed);
}

/// What `LANGUAGE` must be for Chromium to use the language of `setting`,
/// if it does not do so already by the system's `locale`.
pub fn chromium_language(setting: &str, locale: &str) -> Option<&'static str> {
    let base = locale.split(['-', '_', '.', '@']).next().unwrap_or("");
    match setting {
        "sv" if !base.eq_ignore_ascii_case("sv") => Some("sv"),
        "en" if !base.eq_ignore_ascii_case("en") => Some("en_US"),
        _ => None,
    }
}

/// The language the environment asks for, as Chromium reads it: the first of
/// `LANGUAGE`, unless the locale is missing or `C`.
pub fn system_language() -> String {
    let locale = crate::spell::system_locale();
    if locale.is_empty() || locale == "POSIX" || locale.split('.').next() == Some("C") {
        return String::new();
    }
    let list = std::env::var("LANGUAGE").unwrap_or_default();
    match list.split(':').find(|l| !l.is_empty()) {
        Some(first) => first.to_string(),
        None => locale,
    }
}

fn resolve(setting: &str, locale: &str) -> &'static str {
    let wanted = if setting == "system" { locale } else { setting };
    let base = wanted.split(['-', '_', '.', '@']).next().unwrap_or("");
    if base.eq_ignore_ascii_case("sv") {
        "sv"
    } else {
        "en"
    }
}

/// The code of the language in use.
pub fn language() -> &'static str {
    if SWEDISH.load(Ordering::Relaxed) {
        "sv"
    } else {
        "en"
    }
}

const SV: &str = include_str!("../../resources/i18n/sv.json");

fn swedish() -> &'static HashMap<String, String> {
    static MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    MAP.get_or_init(|| {
        serde_json::from_str(SV).unwrap_or_else(|err| {
            tracing::error!("the Swedish texts cannot be read: {err}");
            HashMap::new()
        })
    })
}

/// `text` in the user's language. Pass a literal, so that the test finds it.
/// A key may carry a shortcut after a tab character, which is kept.
pub fn tr(text: &'static str) -> &'static str {
    if language() == "en" {
        return text;
    }
    swedish().get(text).map_or(text, String::as_str)
}

/// As [`tr`], with `{name}` replaced by each value. Values are never searched
/// for placeholders themselves.
pub fn tf(text: &'static str, values: &[(&str, &dyn Display)]) -> String {
    fill(tr(text), values)
}

/// [`tf`] for a text that is translated already, where the key is chosen first.
pub fn fill(text: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let found = after.split_once('}').and_then(|(name, tail)| {
            let value = values.iter().find(|(n, _)| *n == name)?;
            Some((value.1.to_string(), tail))
        });
        match found {
            Some((value, tail)) => {
                out.push_str(&value);
                rest = tail;
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The script `i18n.js`: `t(text, values)` for Ferrite's own pages.
pub fn script() -> String {
    let none = HashMap::new();
    let texts = if language() == "sv" { swedish() } else { &none };
    // `<` cannot end the script early here (it is a file of its own), but
    // U+2028 and friends are escaped by neither: JSON is valid JavaScript.
    let json = serde_json::to_string(texts).unwrap_or_else(|_| "{}".into());
    format!(
        "\"use strict\";\nconst LANG = {:?};\nconst TEXTS = new Map(Object.entries({json}));\n\
         function t(text, values) {{\n  const s = TEXTS.get(text) ?? text;\n  \
         return values ? s.replace(/\\{{(\\w+)\\}}/g, (m, k) => k in values ? String(values[k]) : m) : s;\n}}\n",
        language()
    )
}

/// Translate one of Ferrite's own HTML files: the text between tags and the
/// attributes a user meets.
pub fn html(page: &str) -> String {
    if language() == "en" {
        return page.to_string();
    }
    let mut out = String::with_capacity(page.len() + page.len() / 4);
    for piece in pieces(page) {
        match piece {
            Piece::Other(s) => out.push_str(s),
            Piece::Text(s) => {
                let key = s.trim();
                let start = s.len() - s.trim_start().len();
                out.push_str(&s[..start]);
                out.push_str(swedish().get(key).map_or(key, String::as_str));
                out.push_str(&s[start + key.len()..]);
            }
        }
    }
    out.replacen("<html", "<html lang=\"sv\"", 1)
}

enum Piece<'a> {
    /// Text to translate, possibly with space around it.
    Text(&'a str),
    Other(&'a str),
}

const ATTRIBUTES: [&str; 4] = [" title=\"", " aria-label=\"", " placeholder=\"", " alt=\""];

/// Split a page. Only for Ferrite's own files: no scripts or comments with
/// markup in them, and attributes in double quotes.
fn pieces(page: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut rest = page;
    while let Some(open) = rest.find('<') {
        let (text, tag) = rest.split_at(open);
        push_text(&mut out, text);
        let end = tag.find('>').map_or(tag.len(), |i| i + 1);
        let (mut tag, after) = tag.split_at(end);
        // Attribute values, in the order they stand.
        while let Some((at, len)) = ATTRIBUTES
            .iter()
            .filter_map(|a| tag.find(a).map(|i| (i, a.len())))
            .min()
        {
            let (before, value) = tag.split_at(at + len);
            out.push(Piece::Other(before));
            let close = value.find('"').unwrap_or(value.len());
            let (value, tail) = value.split_at(close);
            push_text(&mut out, value);
            tag = tail;
        }
        out.push(Piece::Other(tag));
        rest = after;
        // Styles, scripts and code are not for translating.
        for (name, end) in [
            ("<style", "</style>"),
            ("<script", "</script>"),
            ("<code", "</code>"),
        ] {
            if tag.starts_with(name) {
                let (inside, after) = rest.split_at(rest.find(end).unwrap_or(rest.len()));
                out.push(Piece::Other(inside));
                rest = after;
            }
        }
    }
    push_text(&mut out, rest);
    out
}

fn push_text<'a>(out: &mut Vec<Piece<'a>>, s: &'a str) {
    let words = s.trim().replace("&nbsp;", "").replace("&minus;", "");
    out.push(if words.chars().filter(|c| c.is_alphabetic()).count() > 1 {
        Piece::Text(s)
    } else {
        Piece::Other(s)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    #[test]
    fn chooses_the_language() {
        assert_eq!(resolve("system", "sv-SE"), "sv");
        assert_eq!(resolve("system", "sv_SE.UTF-8"), "sv");
        assert_eq!(resolve("system", "en-GB"), "en");
        assert_eq!(resolve("system", ""), "en");
        assert_eq!(resolve("en", "sv-SE"), "en");
        assert_eq!(resolve("sv", "en-US"), "sv");
        assert_eq!(resolve("system", "svx"), "en");
    }

    #[test]
    fn fills_in_values_once() {
        let v: &[(&str, &dyn Display)] = &[("a", &"{b}"), ("b", &2)];
        assert_eq!(fill("{a} and {b}, {c} {", v), "{b} and 2, {c} {");
    }

    #[test]
    fn splits_pages() {
        let page = "<style>a {}</style><p class=\"x\" title=\"Go back\">Hi <b>you</b> \
                    <code>run</code> 100% &nbsp;</p>";
        let texts: Vec<&str> = pieces(page)
            .iter()
            .filter_map(|p| match p {
                Piece::Text(s) => Some(s.trim()),
                Piece::Other(_) => None,
            })
            .collect();
        assert_eq!(texts, ["Go back", "Hi", "you"]);
        let whole: String = pieces(page)
            .iter()
            .map(|p| match p {
                Piece::Text(s) | Piece::Other(s) => *s,
            })
            .collect();
        assert_eq!(whole, page);
    }

    fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files(&path, ext, out);
            } else if path.extension().is_some_and(|e| e == ext) {
                out.push(path);
            }
        }
    }

    /// The literals passed to `name(` in Rust or JavaScript source. Escapes are
    /// read as JSON, which is close enough for both; Rust's line continuation
    /// (a backslash at the end of the line) is folded first.
    fn literals(source: &str, name: &str) -> Vec<String> {
        let mut found = Vec::new();
        let call = format!("{name}(");
        for (i, _) in source.match_indices(&call) {
            let before = source[..i].chars().next_back().unwrap_or(' ');
            if before.is_alphanumeric() || before == '_' || before == '.' {
                continue;
            }
            let rest = source[i + call.len()..].trim_start();
            let Some(body) = rest.strip_prefix('"') else {
                continue;
            };
            let mut end = 0;
            let mut escaped = false;
            for (j, c) in body.char_indices() {
                if !escaped && c == '"' {
                    end = j;
                    break;
                }
                escaped = !escaped && c == '\\';
            }
            let mut text = String::new();
            let mut lines = body[..end].split("\\\n");
            text.push_str(lines.next().unwrap_or(""));
            for l in lines {
                text.push_str(l.trim_start());
            }
            let text: String = serde_json::from_str(&format!("\"{text}\""))
                .unwrap_or_else(|e| panic!("cannot read {text:?}: {e}"));
            found.push(text);
        }
        found
    }

    fn placeholders(s: &str) -> BTreeSet<&str> {
        s.split('{')
            .skip(1)
            .filter_map(|p| p.split_once('}').map(|(n, _)| n))
            .collect()
    }

    /// Every text has a translation, and every translation a text.
    #[test]
    fn chromium_is_told_only_a_language_it_does_not_have() {
        assert_eq!(chromium_language("sv", "en_US.UTF-8"), Some("sv"));
        assert_eq!(chromium_language("sv", ""), Some("sv"));
        assert_eq!(chromium_language("sv", "sv_SE.UTF-8"), None);
        assert_eq!(chromium_language("en", "sv_SE.UTF-8"), Some("en_US"));
        assert_eq!(chromium_language("en", "en_GB.UTF-8"), None);
        assert_eq!(chromium_language("system", "sv_SE.UTF-8"), None);
    }

    #[test]
    fn swedish_is_complete() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut keys = BTreeSet::new();
        let mut rust = Vec::new();
        files(&root.join("app/src"), "rs", &mut rust);
        files(&root.join("core/src"), "rs", &mut rust);
        for file in rust {
            if file.ends_with("i18n.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&file).unwrap();
            for name in ["tr", "tf"] {
                keys.extend(literals(&source, name));
            }
        }
        let mut js = Vec::new();
        files(&root.join("ui"), "js", &mut js);
        for file in js {
            keys.extend(literals(&std::fs::read_to_string(&file).unwrap(), "t"));
        }
        let mut html = Vec::new();
        files(&root.join("ui"), "html", &mut html);
        for file in html {
            let page = std::fs::read_to_string(&file).unwrap();
            for piece in pieces(&page) {
                if let Piece::Text(s) = piece {
                    keys.insert(s.trim().to_string());
                }
            }
        }
        let texts = swedish();
        let missing: Vec<&String> = keys.iter().filter(|k| !texts.contains_key(*k)).collect();
        let unused: Vec<&String> = texts.keys().filter(|k| !keys.contains(*k)).collect();
        assert!(
            missing.is_empty() && unused.is_empty(),
            "without Swedish: {}\nno longer used: {}",
            serde_json::to_string_pretty(&missing).unwrap(),
            serde_json::to_string_pretty(&unused).unwrap()
        );
        for (en, sv) in texts {
            assert_eq!(placeholders(en), placeholders(sv), "{en:?}");
            let tail = |s: &str| s.split_once('\t').map(|(_, k)| k.to_string());
            assert_eq!(tail(en), tail(sv), "shortcut of {en:?}");
            assert!(!sv.trim().is_empty(), "{en:?}");
        }
    }
}
