//! UI files compiled into the binary (from `ui/`). Set
//! `FERRITE_UI_DIR` to serve them from disk instead while developing.

use ferrite_core::color_theme::ColorTheme;

macro_rules! ui_files {
    ($($name:literal),* $(,)?) => {
        const FILES: &[(&str, &[u8])] = &[
            $(($name, include_bytes!(concat!("../../../ui/", $name))),)*
        ];
    };
}

ui_files!(
    "chrome.html",
    "chrome.css",
    "chrome.js",
    "agent.html",
    "agent.css",
    "agent.js",
    "suggest.html",
    "suggest.css",
    "suggest.js",
    "reader.css",
    "common.css",
    "common.js",
    "firefox-common.css",
    "firefox-chrome.css",
    "color-themes-common.css",
    "color-themes-chrome.css",
    "newtab.html",
    "history.html",
    "bookmarks.html",
    "downloads.html",
    "settings.html",
    "about.html",
    "newtab.js",
    "history.js",
    "bookmarks.js",
    "downloads.js",
    "settings.js",
    "about.js",
    "icon.svg",
    "fonts/IBMPlexSans-Regular.ttf",
    "fonts/IBMPlexSans-Medium.ttf",
    "fonts/IBMPlexSans-SemiBold.ttf",
    "fonts/IBMPlexMono-Regular.ttf",
    "fonts/IBMPlexMono-Medium.ttf",
);

pub fn mime_for(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "html" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ttf" => "font/ttf",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

/// Look up a UI file by name (no directories allowed, except `fonts/`).
///
/// Standard Ferrite looks like Firefox: its overlay stylesheets are appended to
/// `common.css` and `chrome.css`, followed by the colour themes. Ferrite-mcp
/// keeps the Kladd look.
pub fn get(name: &str) -> Option<Vec<u8>> {
    if name == "i18n.js" {
        return Some(ferrite_core::i18n::script().into_bytes());
    }
    let mut bytes = raw(name)?;
    if name.ends_with(".html") {
        if let Ok(page) = std::str::from_utf8(&bytes) {
            bytes = ferrite_core::i18n::html(page).into_bytes();
        }
    }
    if !ferrite_mcp::edition::MCP_EDITION {
        match name {
            "common.css" => {
                append(&mut bytes, raw("firefox-common.css"));
                append(&mut bytes, Some(ColorTheme::css_vars().into_bytes()));
                append(&mut bytes, raw("color-themes-common.css"));
            }
            "suggest.css" => {
                // The strip's colours first, then the list's own rules.
                let mut all = get("chrome.css")?;
                all.push(b'\n');
                all.extend_from_slice(&bytes);
                bytes = all;
            }
            "chrome.css" => {
                append(&mut bytes, raw("firefox-chrome.css"));
                append(&mut bytes, raw("color-themes-chrome.css"));
            }
            _ => {}
        }
    }
    Some(bytes)
}

fn append(bytes: &mut Vec<u8>, extra: Option<Vec<u8>>) {
    if let Some(extra) = extra {
        bytes.push(b'\n');
        bytes.extend_from_slice(&extra);
    }
}

fn raw(name: &str) -> Option<Vec<u8>> {
    // Flat namespace, except for the fonts under `fonts/`.
    let flat = name.strip_prefix("fonts/").unwrap_or(name);
    if flat.is_empty() || flat.contains('/') || name.contains("..") || name.contains('\\') {
        return None;
    }
    if let Ok(dir) = std::env::var("FERRITE_UI_DIR") {
        if let Ok(bytes) = std::fs::read(std::path::Path::new(&dir).join(name)) {
            return Some(bytes);
        }
    }
    FILES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, bytes)| bytes.to_vec())
}

/// Internal page hosts (`ferrite://<host>/`) and their HTML file.
pub fn page_for_host(host: &str) -> Option<&'static str> {
    Some(match host {
        "app" => "chrome.html",
        "newtab" => "newtab.html",
        "history" => "history.html",
        "bookmarks" => "bookmarks.html",
        "downloads" => "downloads.html",
        "settings" => "settings.html",
        "about" => "about.html",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_themes_only_in_standard_ferrite() {
        for name in ["common.css", "chrome.css"] {
            let css = String::from_utf8(get(name).unwrap()).unwrap();
            let themed = css.contains(":not([data-color=\"default\"])");
            assert_eq!(themed, !ferrite_mcp::edition::MCP_EDITION, "{name}");
        }
    }
}
