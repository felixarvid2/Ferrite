//! Reader view: the article that Readability.js found in an untrusted page,
//! reduced to an allow-list and written out as a page of our own.
//!
//! The page never gets to choose markup. What comes from the browser is a
//! JSON tree; only the element names and attributes below survive, every
//! text and attribute value is escaped, and links and images must be http(s).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use url::Url;

use crate::i18n::{tf, tr};

/// Elements that are written out. None of them runs, loads or submits
/// anything, and none changes how the parser reads what follows.
const KEEP: &[&str] = &[
    "a",
    "abbr",
    "address",
    "article",
    "aside",
    "b",
    "bdi",
    "bdo",
    "blockquote",
    "br",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "u",
    "ul",
    "var",
    "wbr",
];
const VOID: &[&str] = &["br", "col", "hr", "img", "wbr"];

/// Nesting deeper than this is flattened (also keeps the JSON parser's limit).
const MAX_DEPTH: usize = 40;
const MAX_NODES: usize = 40_000;
/// All text and addresses together.
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Node {
    Text(String),
    Element {
        t: String,
        #[serde(default)]
        a: BTreeMap<String, String>,
        #[serde(default)]
        c: Vec<Node>,
    },
}

/// What the extraction script answers.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Article {
    pub title: Option<String>,
    pub byline: Option<String>,
    #[serde(rename = "siteName")]
    pub site_name: Option<String>,
    pub lang: Option<String>,
    pub dir: Option<String>,
    pub content: Vec<Node>,
}

impl Article {
    /// Parse the script's answer. `None` if it is not an article with text.
    pub fn parse(json: &str) -> Option<Article> {
        if json.len() > 2 * MAX_BYTES {
            return None;
        }
        let a: Article = serde_json::from_str(json).ok()?;
        has_text(&a.content).then_some(a)
    }
}

fn has_text(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Text(t) => !t.trim().is_empty(),
        Node::Element { c, .. } => has_text(c),
    })
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Font {
    #[default]
    Serif,
    Sans,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Width {
    Narrow,
    #[default]
    Medium,
    Wide,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    /// Light or dark as Ferrite is.
    #[default]
    Auto,
    Light,
    Sepia,
    Dark,
}

/// Text sizes offered, in CSS pixels (reader.css has a rule for each).
pub const SIZES: [u32; 9] = [15, 16, 17, 19, 21, 23, 26, 29, 32];
pub const DEFAULT_SIZE: u32 = 19;

/// The offered size nearest to `size`.
pub fn snap_size(size: u32) -> u32 {
    SIZES
        .iter()
        .copied()
        .min_by_key(|s| s.abs_diff(size))
        .unwrap_or(DEFAULT_SIZE)
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(default)]
pub struct Prefs {
    pub size: u32,
    pub font: Font,
    pub width: Width,
    pub look: Look,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            size: DEFAULT_SIZE,
            font: Font::default(),
            width: Width::default(),
            look: Look::default(),
        }
    }
}

impl Prefs {
    /// The values of the page's `data-*` attributes. `dark` is what `Auto`
    /// means (`None`: as the desktop, which reader.css finds out itself).
    pub fn attributes(&self, dark: Option<bool>) -> [(&'static str, String); 4] {
        let font = match self.font {
            Font::Serif => "serif",
            Font::Sans => "sans",
        };
        let width = match self.width {
            Width::Narrow => "narrow",
            Width::Medium => "medium",
            Width::Wide => "wide",
        };
        let look = match self.look {
            Look::Auto => match dark {
                Some(true) => "dark",
                Some(false) => "light",
                None => "auto",
            },
            Look::Light => "light",
            Look::Sepia => "sepia",
            Look::Dark => "dark",
        };
        [
            ("size", snap_size(self.size).to_string()),
            ("font", font.to_string()),
            ("width", width.to_string()),
            ("look", look.to_string()),
        ]
    }
}

/// `value` resolved against the article's address, if it is an http(s) one.
fn web_url(base: Option<&Url>, value: &str) -> Option<String> {
    let url = Url::options().base_url(base).parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.into())
}

fn escape(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\0' => {}
            c => out.push(c),
        }
    }
}

fn attribute(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    escape(out, value);
    out.push('"');
}

struct Writer {
    out: String,
    base: Option<Url>,
    nodes: usize,
    bytes: usize,
    words: usize,
}

impl Writer {
    fn spend(&mut self, bytes: usize) -> bool {
        self.nodes += 1;
        self.bytes = self.bytes.saturating_add(bytes);
        self.nodes <= MAX_NODES && self.bytes <= MAX_BYTES
    }

    fn write(&mut self, nodes: &[Node], depth: usize) {
        for node in nodes {
            match node {
                Node::Text(text) => {
                    if !self.spend(text.len()) {
                        return;
                    }
                    self.words += text.split_whitespace().count();
                    escape(&mut self.out, text);
                }
                Node::Element { t, a, c } => {
                    if !self.spend(a.values().map(String::len).sum()) {
                        return;
                    }
                    // The name written is ours, never the page's string.
                    let tag = KEEP.iter().copied().find(|k| *k == t.as_str());
                    match tag.filter(|_| depth < MAX_DEPTH) {
                        Some(tag) => self.element(tag, a, c, depth),
                        // Unknown: keep what is inside it.
                        None if depth < 2 * MAX_DEPTH => self.write(c, depth + 1),
                        None => {}
                    }
                }
            }
        }
    }

    fn element(&mut self, tag: &str, a: &BTreeMap<String, String>, c: &[Node], depth: usize) {
        let base = self.base.clone();
        let get = |name: &str| a.get(name).map(String::as_str);
        let src = get("src").and_then(|v| web_url(base.as_ref(), v));
        if tag == "img" && src.is_none() {
            return;
        }
        self.out.push('<');
        self.out.push_str(tag);
        let out = &mut self.out;
        match tag {
            "a" => {
                if let Some(href) = get("href").and_then(|v| web_url(base.as_ref(), v)) {
                    attribute(out, "href", &href);
                    attribute(out, "rel", "noreferrer");
                }
            }
            "img" => {
                attribute(out, "src", src.as_deref().unwrap_or_default());
                attribute(out, "alt", get("alt").unwrap_or_default());
                attribute(out, "loading", "lazy");
            }
            _ => {}
        }
        let numbers: &[&str] = match tag {
            "img" => &["width", "height"],
            "td" | "th" => &["colspan", "rowspan"],
            "col" | "colgroup" => &["span"],
            "ol" => &["start"],
            "li" => &["value"],
            _ => &[],
        };
        for name in numbers {
            if let Some(n) = get(name).and_then(|v| v.parse::<u16>().ok()) {
                attribute(out, name, &n.to_string());
            }
        }
        for name in ["title", "lang"] {
            if let Some(v) = get(name) {
                attribute(out, name, v);
            }
        }
        if let Some(dir) = get("dir").filter(|d| matches!(*d, "ltr" | "rtl" | "auto")) {
            attribute(out, "dir", dir);
        }
        out.push('>');
        if VOID.contains(&tag) {
            return;
        }
        // Start tags in which the parser drops a leading newline.
        if tag == "pre" {
            out.push('\n');
        }
        self.write(c, depth + 1);
        self.out.push_str("</");
        self.out.push_str(tag);
        self.out.push('>');
    }
}

fn clean_line(text: Option<&str>, max: usize) -> Option<String> {
    let line: String = text?.split_whitespace().collect::<Vec<_>>().join(" ");
    let line: String = line.chars().take(max).collect();
    (!line.is_empty()).then_some(line)
}

/// The reader page: fixed markup around the article. `url` is the original
/// address; `attrs` are [`Prefs::attributes`].
pub fn render(article: &Article, url: &str, attrs: &[(&str, String)]) -> String {
    let base = Url::parse(url).ok();
    let mut body = Writer {
        out: String::new(),
        base: base.clone(),
        nodes: 0,
        bytes: 0,
        words: 0,
    };
    body.write(&article.content, 0);

    let title = clean_line(article.title.as_deref(), 400).unwrap_or_else(|| tr("Article").into());
    let mut out = String::from("<!DOCTYPE html>\n<html");
    if let Some(lang) = clean_line(article.lang.as_deref(), 35) {
        attribute(&mut out, "lang", &lang);
    }
    if article.dir.as_deref() == Some("rtl") {
        attribute(&mut out, "dir", "rtl");
    }
    for (name, value) in attrs {
        attribute(&mut out, &format!("data-{name}"), value);
    }
    out.push_str(
        ">\n<head><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>",
    );
    escape(&mut out, &title);
    out.push_str(
        "</title><link rel=\"stylesheet\" href=\"/reader.css\"></head>\n<body><main><header>",
    );
    if let Some(link) = web_url(None, url) {
        let host = base
            .as_ref()
            .and_then(|u| u.host_str())
            .unwrap_or_default()
            .trim_start_matches("www.");
        let site = clean_line(article.site_name.as_deref(), 100);
        out.push_str("<p class=\"site\"><a");
        attribute(&mut out, "href", &link);
        out.push_str(" rel=\"noreferrer\">");
        escape(&mut out, host);
        out.push_str("</a>");
        if let Some(site) = site.filter(|s| !s.eq_ignore_ascii_case(host)) {
            out.push_str("<span>");
            escape(&mut out, &site);
            out.push_str("</span>");
        }
        out.push_str("</p>");
    }
    out.push_str("<h1>");
    escape(&mut out, &title);
    out.push_str("</h1>");
    if let Some(byline) = clean_line(article.byline.as_deref(), 200) {
        out.push_str("<p class=\"byline\">");
        escape(&mut out, &byline);
        out.push_str("</p>");
    }
    let minutes = body.words.div_ceil(220).max(1);
    out.push_str("<p class=\"time\">");
    escape(&mut out, &tf("{n} min read", &[("n", &minutes)]));
    out.push_str("</p></header><article>");
    out.push_str(&body.out);
    out.push_str("</article></main></body></html>\n");
    out
}

/// Is the page on this computer or the local network? Judged by the address
/// alone: names that only resolve to such an address are not recognised.
pub fn is_local(url: &str) -> bool {
    use url::Host;
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80
        }
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            !name.contains('.') || name.ends_with(".local") || name.ends_with(".localhost")
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(content: serde_json::Value) -> String {
        let a = Article::parse(&json!({ "title": "T", "content": content }).to_string()).unwrap();
        render(
            &a,
            "https://news.example/a/b.html",
            &Prefs::default().attributes(Some(true)),
        )
    }

    fn article_of(page: &str) -> &str {
        let from = page.find("<article>").unwrap() + "<article>".len();
        &page[from..page.find("</article></main>").unwrap()]
    }

    #[test]
    fn hostile_elements_and_attributes_are_dropped() {
        let out = page(json!([
            { "t": "script", "c": ["alert(1)"] },
            { "t": "style", "c": ["body{}"] },
            { "t": "svg", "a": { "onload": "x" }, "c": [{ "t": "p", "c": ["in svg"] }] },
            { "t": "iframe", "a": { "src": "https://a.example/" } },
            { "t": "form", "a": { "action": "https://a.example/" }, "c": [{ "t": "input" }] },
            { "t": "meta", "a": { "http-equiv": "refresh", "content": "0;url=ferrite://settings" } },
            { "t": "base", "a": { "href": "https://evil.example/" } },
            { "t": "template", "c": [{ "t": "template", "c": ["nested"] }] },
            { "t": "p onclick=alert(1)", "c": ["odd name"] },
            { "t": "P", "c": ["upper"] },
            { "t": "p", "a": { "onclick": "x", "onerror": "x", "style": "x", "id": "x", "class": "x", "srcdoc": "x" }, "c": ["text"] },
        ]));
        assert_eq!(
            article_of(&out),
            "alert(1)body{}in svg".replace("in svg", "<p>in svg</p>")
                + "nestedodd nameupper<p>text</p>"
        );
        for bad in [
            "<script",
            "<style",
            "<svg",
            "<iframe",
            "<form",
            "<input",
            "http-equiv",
            "<base",
            "onclick=",
            "onerror",
            "srcdoc",
            "evil.example",
        ] {
            assert!(!article_of(&out).contains(bad), "{bad}");
        }
    }

    #[test]
    fn only_web_links_and_images() {
        let link = |href: &str| json!({ "t": "a", "a": { "href": href }, "c": ["l"] });
        let out = page(json!([
            link("javascript:alert(1)"),
            link(" JaVaScRiPt:alert(1)"),
            link("java\nscript:alert(1)"),
            link("data:text/html,x"),
            link("ferrite://settings"),
            link("ferrite-reader://article/x"),
            link("file:///etc/passwd"),
            link("vbscript:x"),
            link("../c?q=\"><script>"),
            { "t": "img", "a": { "src": "data:image/svg+xml,<svg onload=alert(1)>" } },
            { "t": "img", "a": { "src": "ferrite://app/icon.svg" } },
            { "t": "img", "a": { "src": "/i.png", "alt": "\"><script>x</script>", "width": "10\" onload=\"x" } },
        ]));
        let body = article_of(&out);
        assert_eq!(body.matches("href=").count(), 1, "{body}");
        assert!(body.contains("href=\"https://news.example/c?q=%22%3E%3Cscript%3E\""));
        assert_eq!(body.matches("<img").count(), 1);
        assert!(body.contains(
            "src=\"https://news.example/i.png\" alt=\"&quot;&gt;&lt;script&gt;x&lt;/script&gt;\""
        ));
        for bad in [
            "javascript:",
            "data:",
            "ferrite",
            "file:",
            "onload=\"",
            "<script",
        ] {
            assert!(!body.contains(bad), "{bad}");
        }
    }

    #[test]
    fn text_and_header_are_escaped() {
        let a = Article::parse(
            &json!({ "title": "</title><script>a</script>", "byline": "<img src=x onerror=1>",
                "siteName": "\"><b>", "lang": "en\" onload=\"x", "dir": "evil",
                "content": ["</article><script>alert(1)</script>"] })
            .to_string(),
        )
        .unwrap();
        let out = render(
            &a,
            "https://news.example/\"><script>",
            &Prefs::default().attributes(Some(false)),
        );
        assert!(!out.contains("<script"), "{out}");
        assert!(!out.contains("<img"));
        assert!(!out.contains("onload=\""));
        assert!(!out.contains("dir="));
        assert!(out.contains("data-look=\"light\""));
    }

    #[test]
    fn deep_and_huge_trees_are_bounded() {
        let mut node = json!("leaf");
        for _ in 0..55 {
            node = json!({ "t": "div", "c": [node] });
        }
        let out = page(json!([node]));
        assert_eq!(article_of(&out).matches("<div>").count(), MAX_DEPTH);
        assert!(out.contains("leaf"));
        let mut many = vec![json!("x")];
        many.extend((0..MAX_NODES + 100).map(|_| json!({ "t": "br" })));
        let out = page(json!(many));
        assert!(out.matches("<br>").count() <= MAX_NODES);
        assert!(Article::parse("{\"content\":[]}").is_none());
        assert!(Article::parse("{\"content\":[{\"t\":\"p\",\"c\":[\"  \"]}]}").is_none());
        assert!(Article::parse("null").is_none());
        assert!(Article::parse("<html>").is_none());
    }

    #[test]
    fn preferences() {
        assert_eq!(snap_size(0), 15);
        assert_eq!(snap_size(20), 19);
        assert_eq!(snap_size(99), 32);
        let p: Prefs = serde_json::from_str(r#"{"font":"sans"}"#).unwrap();
        assert_eq!((p.size, p.font, p.look), (19, Font::Sans, Look::Auto));
    }

    #[test]
    fn local_addresses() {
        for url in [
            "http://127.0.0.1:8/a",
            "http://192.168.1.5/",
            "http://10.0.0.1/",
            "http://wiki/",
            "http://nas.local/",
            "http://[::1]/",
        ] {
            assert!(is_local(url), "{url}");
        }
        for url in [
            "https://example.com/",
            "http://8.8.8.8/",
            "data:text/html,x",
            "http://local.example.com/",
        ] {
            assert!(!is_local(url), "{url}");
        }
    }
}
