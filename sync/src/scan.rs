//! One pass over the application's data: record what changed there, and work
//! out what has to change there.

use std::collections::{BTreeMap, HashMap, HashSet};

use base64::Engine as _;
use blake2::{Blake2s256, Digest};
use serde_json::{json, Value};

use crate::bookmarks::*;
use crate::data::*;
use crate::record::*;
use crate::replica::{Ctx, Replica};

/// The local data as scanned, needed to plan against it after merging.
pub(crate) struct Scanned {
    want: Collections,
    local: Local,
    assign: Vec<BookmarkOp>,
    recorded: Vec<String>,
}

pub(crate) fn history_id(url: &str) -> String {
    let digest = Blake2s256::digest(url.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest.get(..16).unwrap_or_default())
}

/// This device as the others see it.
pub(crate) struct Device<'a> {
    pub name: &'a str,
    pub kind: &'a str,
}

pub(crate) fn scan(
    replica: &mut Replica,
    ctx: Ctx,
    device: &Device,
    want: Collections,
    mut local: Local,
) -> Scanned {
    let mut assign = Vec::new();
    let mut recorded = Vec::new();
    if want.bookmarks {
        match &mut local.bookmarks {
            Bookmarks::Tree(rows) => assign = scan_tree(replica, ctx, rows),
            Bookmarks::Flat(rows) => recorded = scan_flat(replica, ctx, rows),
        }
    } else {
        // Out of sight is not deleted: after switching a collection on again
        // its items are fetched, not removed.
        forget_here(replica, BOOKMARKS);
    }
    // Neither history nor the tabs of others are kept while switched off.
    replica.drop_unwanted(ctx.me, want);
    if want.history {
        scan_history(replica, ctx, &local.history);
    } else {
        forget_here(replica, HISTORY);
    }
    if want.settings {
        scan_settings(replica, ctx, &local.settings);
    } else {
        forget_here(replica, SETTINGS);
    }
    scan_tabs(replica, ctx, device, want.tabs.then_some(&local.tabs));
    Scanned {
        want,
        local,
        assign,
        recorded,
    }
}

fn forget_here(replica: &mut Replica, c: &str) {
    for (key, e) in replica.entries.iter_mut() {
        if key.0 == c {
            e.here = false;
        }
    }
}

/// The rows that take part: web addresses, recent enough, newest first.
fn history_rows(rows: &[HistoryItem], now: u64) -> Vec<HistoryItem> {
    let oldest = now.saturating_sub(HISTORY_AGE_MS) as i64;
    let mut list: Vec<HistoryItem> = rows
        .iter()
        .filter(|h| h.last >= oldest && web_url(&h.url))
        .map(|h| HistoryItem {
            url: h.url.clone(),
            title: clip(&h.title, MAX_TITLE).into(),
            last: h.last,
            count: h.count.clamp(0, i64::from(i32::MAX)),
        })
        .collect();
    list.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.url.cmp(&b.url)));
    list.truncate(HISTORY_MAX);
    list
}

fn history_value(h: &HistoryItem) -> Value {
    json!({"url": h.url, "title": h.title, "last": h.last, "count": h.count})
}

fn matches_history(r: &Record, h: &HistoryItem) -> bool {
    r.str("title") == h.title && r.u64("last") as i64 == h.last && r.u64("count") as i64 == h.count
}

fn scan_history(replica: &mut Replica, ctx: Ctx, rows: &[HistoryItem]) {
    let list = history_rows(rows, ctx.now);
    // A full list says nothing about what is older than its last entry.
    let floor = (rows.len() >= HISTORY_MAX).then(|| list.last().map_or(0, |h| h.last));
    let mut present = HashSet::new();
    let resumed = std::mem::take(&mut replica.history_resumed);
    for h in &list {
        let id = history_id(&h.url);
        let entry = replica.get(HISTORY, &id);
        let change = match entry {
            None => true,
            // History was off: a row older than a deletion does not undo it.
            Some(e) if e.r.deleted() => !resumed || h.last > ms_of(e.r.t) as i64,
            // Found here for the first time: the newer visit wins.
            Some(e) if !e.here => h.last > e.r.u64("last") as i64,
            Some(e) => !matches_history(&e.r, h),
        };
        if change {
            let stamp = match entry {
                None if !replica.merged => Some(replica.base),
                // Back after being off: as old as the visit, so that a peer's
                // newer visit of the same page wins.
                None if resumed => Some(hlc((h.last.max(0) as u64).min(ctx.now))),
                _ => None,
            };
            replica.write(ctx, HISTORY, &id, history_value(h), stamp);
        }
        if replica.get(HISTORY, &id).is_some_and(|e| !e.r.deleted()) {
            replica.set_here(HISTORY, &id, true);
        }
        present.insert(id);
    }
    let gone: Vec<(String, i64)> = replica
        .collection(HISTORY)
        .filter(|(id, e)| e.here && !e.r.deleted() && !present.contains(*id))
        .map(|(id, e)| (id.clone(), e.r.u64("last") as i64))
        .collect();
    for (id, last) in gone {
        let aged = (last.max(0) as u64).saturating_add(HISTORY_AGE_MS) < ctx.now;
        if aged || !replica.merged {
            replica.remove(HISTORY, &id);
        } else if floor.is_some_and(|f| last <= f) {
            replica.set_here(HISTORY, &id, false);
        } else {
            replica.delete(ctx, HISTORY, &id);
        }
    }
}

fn scan_settings(replica: &mut Replica, ctx: Ctx, settings: &BTreeMap<String, Value>) {
    for (key, v) in settings {
        if !valid_setting(key, v) {
            continue;
        }
        let entry = replica.get(SETTINGS, key);
        // Found here for the first time but known elsewhere: theirs wins.
        let change = match entry {
            None => true,
            Some(e) => e.here && e.r.v != *v,
        };
        if change {
            let stamp = (entry.is_none() && !replica.merged).then_some(replica.base);
            replica.write(ctx, SETTINGS, key, v.clone(), stamp);
        }
        replica.set_here(SETTINGS, key, true);
    }
}

/// The open tabs, limited in number and size.
fn tab_list(tabs: &[Tab]) -> Vec<Tab> {
    let mut size = 0;
    tabs.iter()
        .filter(|t| web_url(&t.url))
        .take(MAX_TABS)
        .map(|t| Tab {
            url: t.url.clone(),
            title: clip(&t.title, MAX_TITLE).into(),
        })
        .take_while(|t| {
            // Escaping can make a string several times longer.
            size += serde_json::to_string(t).map_or(MAX_TABS_BYTES, |s| s.len() + 1);
            size < MAX_TABS_BYTES
        })
        .collect()
}

fn scan_tabs(replica: &mut Replica, ctx: Ctx, device: &Device, tabs: Option<&Vec<Tab>>) {
    let entry = replica.get(TABS, ctx.me).filter(|e| !e.r.deleted());
    let Some(tabs) = tabs else {
        if entry.is_some() {
            replica.delete(ctx, TABS, ctx.me);
        }
        return;
    };
    let mut value = json!({"name": device.name, "kind": device.kind, "tabs": tab_list(tabs)});
    let same = entry.is_some_and(|e| {
        ["name", "kind", "tabs"]
            .iter()
            .all(|f| e.r.v.get(*f) == value.get(*f))
    });
    if !same {
        if let Value::Object(v) = &mut value {
            v.insert("at".into(), ctx.now.into());
        }
        replica.write(ctx, TABS, ctx.me, value, None);
    }
}

/// What the database has to change to match the records.
pub(crate) fn plan(replica: &Replica, ctx: Ctx, scanned: &Scanned) -> Changes {
    let mut changes = Changes::default();
    let local = &scanned.local;
    if scanned.want.bookmarks {
        changes.bookmarks = scanned.assign.clone();
        changes.bookmarks.extend(match &local.bookmarks {
            Bookmarks::Tree(rows) => plan_tree(replica, rows),
            Bookmarks::Flat(rows) => plan_flat(replica, rows, &scanned.recorded),
        });
    }
    if scanned.want.history {
        let rows = history_rows(&local.history, ctx.now);
        let have: HashMap<&str, &HistoryItem> = rows.iter().map(|h| (h.url.as_str(), h)).collect();
        // A full list cannot show entries older than its end; do not keep
        // handing those back.
        let floor = if local.history.len() >= HISTORY_MAX {
            rows.last().map_or(0, |h| h.last)
        } else {
            i64::MIN
        };
        for (id, e) in replica.collection(HISTORY) {
            if e.r.deleted() || (e.r.u64("last") as i64) < floor {
                continue;
            }
            let url = e.r.str("url");
            if history_id(url) != *id {
                continue; // one entry per address
            }
            if have.get(url).is_none_or(|h| !matches_history(&e.r, h)) {
                changes.history.push(HistoryOp::Put(HistoryItem {
                    url: url.into(),
                    title: e.r.str("title").into(),
                    last: e.r.u64("last") as i64,
                    count: e.r.u64("count") as i64,
                }));
            }
        }
        changes.history.extend(
            rows.iter()
                .filter(|h| {
                    replica
                        .get(HISTORY, &history_id(&h.url))
                        .is_some_and(|e| e.r.deleted())
                })
                .map(|h| HistoryOp::Remove { url: h.url.clone() }),
        );
    }
    if scanned.want.settings {
        for (key, v) in &local.settings {
            // A value that is not synced (an address without a scheme) is the
            // user's; leave it.
            if !valid_setting(key, v) {
                continue;
            }
            if let Some(e) = replica.get(SETTINGS, key).filter(|e| !e.r.deleted()) {
                if e.r.v != *v && valid_setting(key, &e.r.v) {
                    changes.settings.insert(key.clone(), e.r.v.clone());
                }
            }
        }
    }
    changes
}

/// Note that the database took the plan.
pub(crate) fn applied(replica: &mut Replica, scanned: &Scanned, changes: &Changes) {
    if scanned.want.bookmarks {
        match scanned.local.bookmarks {
            Bookmarks::Tree(_) => applied_tree(replica),
            Bookmarks::Flat(_) => applied_flat(replica),
        }
    }
    for op in &changes.history {
        match op {
            HistoryOp::Put(h) => replica.set_here(HISTORY, &history_id(&h.url), true),
            HistoryOp::Remove { url } => replica.set_here(HISTORY, &history_id(url), false),
        }
    }
}
