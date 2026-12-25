//! Records, the hybrid logical clock and the merge rule.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub(crate) const BOOKMARKS: &str = "bookmarks";
pub(crate) const HISTORY: &str = "history";
pub(crate) const TABS: &str = "tabs";
pub(crate) const SETTINGS: &str = "settings";
pub(crate) const SENT: &str = "sent";

pub(crate) const MAX_URL: usize = 4096;
pub(crate) const MAX_TITLE: usize = 1024;
pub(crate) const MAX_NAME: usize = 64;
pub(crate) const MAX_TABS: usize = 500;
/// Serialised size of one device's tab list; keeps a record well inside a message.
pub(crate) const MAX_TABS_BYTES: usize = 256 * 1024;
pub(crate) const HISTORY_MAX: usize = 5000;
pub(crate) const HISTORY_AGE_MS: u64 = 90 * DAY_MS;
pub(crate) const TOMBSTONE_AGE_MS: u64 = 180 * DAY_MS;
pub(crate) const DAY_MS: u64 = 24 * 3600 * 1000;

const MAX_COLLECTION: usize = 32;
const MAX_ID: usize = 128;
const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_EXTRA_BYTES: usize = 4 * 1024;
const MAX_AHEAD_MS: u64 = DAY_MS;
/// How deep a value may be nested.
const MAX_DEPTH: usize = 16;
/// How far a peer's stamps move our own clock ahead of our time.
const MAX_CLOCK_LEAD_MS: u64 = 5 * 60 * 1000;

/// One synced item. `v == null` means deleted.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub(crate) struct Record {
    pub c: String,
    pub id: String,
    #[serde(default)]
    pub v: Value,
    /// Hybrid logical clock: milliseconds * 2^16 + counter.
    pub t: u64,
    /// The device that made this version.
    pub d: String,
    /// Keys from a newer version; kept and passed on.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Record {
    pub fn deleted(&self) -> bool {
        self.v.is_null()
    }

    pub fn key(&self) -> (String, String) {
        (self.c.clone(), self.id.clone())
    }

    /// A string field of the value.
    pub fn str(&self, field: &str) -> &str {
        self.v.get(field).and_then(Value::as_str).unwrap_or("")
    }

    pub fn u64(&self, field: &str) -> u64 {
        self.v.get(field).and_then(Value::as_u64).unwrap_or(0)
    }
}

/// Which of two versions of the same record wins. The greater `(t, d)` wins;
/// the content only breaks the tie that two copies of a device could produce,
/// so that merging never depends on the order.
pub(crate) fn compare(a: &Record, b: &Record) -> Ordering {
    a.t.cmp(&b.t).then_with(|| a.d.cmp(&b.d)).then_with(|| {
        if a.v == b.v && a.extra == b.extra {
            Ordering::Equal
        } else {
            canonical(a).cmp(&canonical(b))
        }
    })
}

fn canonical(r: &Record) -> String {
    format!("{}{}", r.v, Value::Object(r.extra.clone()))
}

pub(crate) fn ms_of(t: u64) -> u64 {
    t >> 16
}

pub(crate) fn hlc(ms: u64) -> u64 {
    ms.saturating_mul(1 << 16)
}

/// The next stamp: the wall clock, but never behind anything already seen.
pub(crate) fn tick(last: &mut u64, now_ms: u64) -> u64 {
    *last = hlc(now_ms).max(last.saturating_add(1));
    *last
}

/// A peer's stamp as far as our own clock follows it.
pub(crate) fn follow(t: u64, now_ms: u64) -> u64 {
    t.min(hlc(now_ms.saturating_add(MAX_CLOCK_LEAD_MS)))
}

/// A stamp more than a day ahead would win over every later edit; refuse it.
pub(crate) fn too_far_ahead(t: u64, now_ms: u64) -> bool {
    ms_of(t) > now_ms.saturating_add(MAX_AHEAD_MS)
}

/// Only http(s), within the length limit. Everything else stays on its device.
pub(crate) fn web_url(u: &str) -> bool {
    u.len() <= MAX_URL
        && url::Url::parse(u)
            .map(|p| matches!(p.scheme(), "http" | "https") && p.has_host())
            .unwrap_or(false)
}

/// `s` cut to at most `max` bytes on a character boundary.
pub(crate) fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.get(..end).unwrap_or("")
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(|b| b.is_ascii_graphic())
}

/// Is this a settings value that every Ferrite may safely take over?
pub(crate) fn valid_setting(key: &str, v: &Value) -> bool {
    let text = v.as_str();
    match key {
        "search_engine" => text.is_some_and(|s| {
            !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        }),
        "custom_search_url" => text.is_some_and(|s| s.is_empty() || web_url(s)),
        // The new tab page is the default homepage; no other internal address is taken.
        "homepage" => text.is_some_and(|s| s.is_empty() || s == "ferrite://newtab/" || web_url(s)),
        "adblock_enabled" | "send_do_not_track" => v.is_boolean(),
        "adblock_exceptions" => v.as_array().is_some_and(|a| {
            a.len() <= 2000
                && a.iter().all(|h| {
                    h.as_str().is_some_and(|h| {
                        !h.is_empty()
                            && h.len() <= 253
                            && h.chars().all(|c| !c.is_whitespace() && c != '/')
                    })
                })
        }),
        "theme" => matches!(text, Some("dark" | "light" | "system")),
        "color_theme" => matches!(
            text,
            Some(
                "default"
                    | "blue"
                    | "green"
                    | "purple"
                    | "pink"
                    | "red"
                    | "orange"
                    | "yellow"
                    | "graphite"
            )
        ),
        _ => false,
    }
}

pub(crate) fn valid_pos(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= crate::order::MAX_KEY
        && p.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn valid_tabs(v: &Value) -> bool {
    let Some(tabs) = v.get("tabs").and_then(Value::as_array) else {
        return false;
    };
    tabs.len() <= MAX_TABS
        && tabs.iter().all(|t| {
            t.get("url").and_then(Value::as_str).is_some_and(web_url)
                && t.get("title")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.len() <= MAX_TITLE)
        })
}

/// Is `v` nested deeper than `left`? A scalar has depth 0.
fn deeper_than(v: &Value, left: usize) -> bool {
    match v {
        Value::Array(a) => left == 0 || a.iter().any(|v| deeper_than(v, left - 1)),
        Value::Object(o) => left == 0 || o.values().any(|v| deeper_than(v, left - 1)),
        _ => false,
    }
}

/// A time in milliseconds that is a number, not negative and at most a day ahead.
fn past_or_near(v: Option<&Value>, now_ms: u64) -> bool {
    v.and_then(Value::as_u64)
        .is_some_and(|t| t <= now_ms.saturating_add(MAX_AHEAD_MS))
}

/// Check a record from the network or from disk. Unknown collections only have
/// size limits: they are kept and passed on, never acted upon.
pub(crate) fn valid(r: &Record, now_ms: u64) -> bool {
    if r.c.is_empty()
        || r.c.len() > MAX_COLLECTION
        || !valid_id(&r.id)
        || !valid_id(&r.d)
        || r.t == 0
        || too_far_ahead(r.t, now_ms)
    {
        return false;
    }
    let size = |v: &Value| serde_json::to_vec(v).map_or(usize::MAX, |b| b.len());
    let limit = if r.c == TABS {
        MAX_TABS_BYTES + 1024
    } else {
        MAX_VALUE_BYTES
    };
    if deeper_than(&r.v, MAX_DEPTH) || r.extra.values().any(|v| deeper_than(v, MAX_DEPTH - 1)) {
        return false;
    }
    if size(&r.v) > limit
        || (!r.extra.is_empty() && size(&Value::Object(r.extra.clone())) > MAX_EXTRA_BYTES)
    {
        return false;
    }
    if r.c == TABS && r.id != r.d {
        return false; // only the device itself writes its tabs
    }
    if r.deleted() {
        return r.c != SETTINGS; // settings are never removed
    }
    let title_ok = |f: &str| {
        r.v.get(f)
            .and_then(Value::as_str)
            .is_some_and(|s| s.len() <= MAX_TITLE)
    };
    match r.c.as_str() {
        BOOKMARKS => {
            let kind_ok = match r.str("kind") {
                "folder" => r.str("url").is_empty(),
                "url" => web_url(r.str("url")),
                _ => false,
            };
            kind_ok && title_ok("title") && valid_id(r.str("parent")) && valid_pos(r.str("pos"))
        }
        HISTORY => {
            let count = r.v.get("count").and_then(Value::as_u64);
            web_url(r.str("url"))
                && title_ok("title")
                && past_or_near(r.v.get("last"), now_ms)
                && count.is_some_and(|c| c <= i32::MAX as u64)
        }
        TABS => valid_tabs(&r.v),
        SETTINGS => valid_setting(&r.id, &r.v),
        SENT => {
            web_url(r.str("url"))
                && title_ok("title")
                && valid_id(r.str("to"))
                && valid_id(r.str("from"))
                && past_or_near(r.v.get("at"), now_ms)
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rng;
    use serde_json::json;

    fn random(rng: &mut Rng) -> Record {
        let mut extra = Map::new();
        if rng.below(4) == 0 {
            extra.insert("x".into(), json!(rng.below(2)));
        }
        Record {
            c: "bookmarks".into(),
            id: "a".into(),
            v: match rng.below(3) {
                0 => Value::Null,
                n => json!({ "title": n }),
            },
            t: rng.below(3) as u64 + 1,
            d: format!("d{}", rng.below(2)),
            extra,
        }
    }

    fn merge<'a>(a: &'a Record, b: &'a Record) -> &'a Record {
        if compare(b, a) == Ordering::Greater {
            b
        } else {
            a
        }
    }

    #[test]
    fn merge_laws() {
        let mut rng = Rng::new(7);
        for _ in 0..5000 {
            let (a, b, c) = (random(&mut rng), random(&mut rng), random(&mut rng));
            assert_eq!(merge(&a, &b), merge(&b, &a));
            assert_eq!(merge(merge(&a, &b), &c), merge(&a, merge(&b, &c)));
            assert_eq!(merge(&a, &a), &a);
        }
    }

    #[test]
    fn clock() {
        let now = 1_800_000_000_000;
        let mut last = 0;
        let a = tick(&mut last, now);
        let b = tick(&mut last, now);
        let c = tick(&mut last, now - 5000); // the wall clock went back
        assert!(a < b && b < c && ms_of(c) == now);
        assert!(!too_far_ahead(hlc(now + DAY_MS), now));
        assert!(too_far_ahead(hlc(now + DAY_MS + 1), now));
        assert!(too_far_ahead(u64::MAX, now));
        let mut max = u64::MAX;
        assert_eq!(tick(&mut max, now), u64::MAX);
    }

    fn nested(depth: usize) -> Value {
        (0..depth).fold(json!(1), |v, _| json!([v]))
    }

    #[test]
    fn deep_values_refused() {
        assert!(valid(&record("new_thing", nested(16)), 1000));
        assert!(!valid(&record("new_thing", nested(17)), 1000));
        let mut r = record("new_thing", json!(1));
        r.extra.insert("x".into(), nested(15));
        assert!(valid(&r, 1000));
        r.extra.insert("x".into(), nested(16));
        assert!(!valid(&r, 1000));
    }

    #[test]
    fn times_and_counts_in_range() {
        let now = 10 * DAY_MS;
        let history = |last: Value, count: Value| {
            record(
                HISTORY,
                json!({"url":"https://a.com/","title":"a","last":last,"count":count}),
            )
        };
        assert!(valid(&history(json!(now + DAY_MS), json!(i32::MAX)), now));
        assert!(valid(&history(json!(0), json!(0)), now));
        for (last, count) in [
            (json!(now + DAY_MS + 1), json!(1)),
            (json!(-1), json!(1)),
            (json!("1"), json!(1)),
            (json!(1), json!(-1)),
            (json!(1), json!(i32::MAX as u64 + 1)),
            (json!(1), Value::Null),
        ] {
            assert!(
                !valid(&history(last.clone(), count.clone()), now),
                "{last} {count}"
            );
        }
        let sent = |at: u64| {
            record(
                SENT,
                json!({"to":"a","from":"b","url":"https://a.com/","title":"","at":at}),
            )
        };
        assert!(valid(&sent(now + DAY_MS), now));
        assert!(!valid(&sent(now + DAY_MS + 1), now));
    }

    fn record(c: &str, v: Value) -> Record {
        Record {
            c: c.into(),
            id: "i".into(),
            v,
            t: hlc(1000),
            d: "d".into(),
            extra: Map::new(),
        }
    }

    #[test]
    fn invalid_values_refused() {
        let bm = |url: &str, title: &str| {
            record(
                BOOKMARKS,
                json!({"kind":"url","parent":"bar","pos":"V","url":url,"title":title}),
            )
        };
        assert!(valid(&bm("https://a.com/", "A"), 1000));
        for url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ferrite://settings/",
            "data:,x",
            "",
        ] {
            assert!(!valid(&bm(url, "A"), 1000), "{url}");
        }
        assert!(!valid(
            &bm(&format!("https://a.com/{}", "x".repeat(5000)), "A"),
            1000
        ));
        assert!(!valid(&bm("https://a.com/", &"t".repeat(2000)), 1000));
        assert!(!valid(
            &record("new_thing", json!("x".repeat(70_000))),
            1000
        ));
        assert!(valid(&record("new_thing", json!({"any": 1})), 1000));
        assert!(!valid(&record(SETTINGS, Value::Null), 1000));
        let mut s = record(SETTINGS, json!("javascript:1"));
        s.id = "homepage".into();
        assert!(!valid(&s, 1000));
        let mut ahead = record("new_thing", json!(1));
        ahead.t = hlc(1000 + DAY_MS * 2);
        assert!(!valid(&ahead, 1000));
    }
}
