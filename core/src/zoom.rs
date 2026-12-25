//! Zoom per site. Chromium keeps the levels itself (the preference
//! `partition.per_host_zoom_levels`, `{partition: {host: {zoom_level}}}`);
//! here are the numbers and the reading and editing of that value.

use serde_json::{Map, Value};

/// Ferrite's own pages zoom like any site but are not sites.
const OWN_HOSTS: &[&str] = &[
    "app",
    "newtab",
    "history",
    "bookmarks",
    "downloads",
    "settings",
    "about",
    "article",
];

/// Zoom level (CEF, Chromium) of a zoom factor in percent.
pub fn level(percent: u32) -> f64 {
    (f64::from(percent.clamp(25, 500)) / 100.0).ln() / 1.2f64.ln()
}

pub fn percent(level: f64) -> u32 {
    (1.2f64.powf(level) * 100.0).round() as u32
}

/// The site that a page's zoom belongs to (`None`: nothing is remembered).
pub fn site_of(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.host_str().map(str::to_string))?
}

/// The sites with a zoom of their own, sorted by name, as (host, percent).
pub fn sites(prefs: &Value) -> Vec<(String, u32)> {
    let mut list: Vec<(String, u32)> = prefs
        .as_object()
        .into_iter()
        .flat_map(Map::values)
        .filter_map(Value::as_object)
        .flatten()
        .filter(|(host, _)| !OWN_HOSTS.contains(&host.as_str()))
        .filter_map(|(host, v)| {
            // Older profiles store the level as a bare number.
            let level = v.get("zoom_level").unwrap_or(v).as_f64()?;
            Some((host.clone(), percent(level)))
        })
        .collect();
    list.sort();
    list.dedup_by(|a, b| a.0 == b.0);
    list
}

/// `prefs` without `host`.
pub fn without(prefs: &Value, host: &str) -> Value {
    let mut out = prefs.clone();
    for partition in out.as_object_mut().into_iter().flat_map(Map::values_mut) {
        if let Some(hosts) = partition.as_object_mut() {
            hosts.remove(host);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn levels() {
        assert_eq!(level(100), 0.0);
        for p in [25, 50, 80, 100, 125, 150, 200, 500] {
            assert_eq!(percent(level(p)), p);
        }
        assert_eq!(percent(level(0)), 25);
        assert_eq!(percent(1.2239010857415449), 125);
    }

    #[test]
    fn sites_of_addresses() {
        assert_eq!(
            site_of("https://www.A.example:8/x").as_deref(),
            Some("www.a.example")
        );
        for none in [
            "ferrite://settings/",
            "file:///a",
            "about:blank",
            "data:text/html,x",
            "",
        ] {
            assert_eq!(site_of(none), None, "{none}");
        }
    }

    #[test]
    fn reading_and_removing_the_preference() {
        let prefs = json!({ "x": {
            "b.example": { "zoom_level": 1.2239010857415449, "last_modified": "1" },
            "a.example": -1.2239010857415449,
            "settings": { "zoom_level": 1.0 },
        }});
        assert_eq!(
            sites(&prefs),
            vec![
                ("a.example".to_string(), 80),
                ("b.example".to_string(), 125)
            ]
        );
        assert_eq!(
            sites(&without(&prefs, "a.example")),
            vec![("b.example".to_string(), 125)]
        );
        assert!(sites(&json!(null)).is_empty());
    }
}
