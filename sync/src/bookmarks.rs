//! Between the database's bookmarks and the replica's records.
//!
//! A scan turns what changed in the database into records; a plan turns what
//! changed in the records into steps for the database. Neither ever removes a
//! row it cannot account for.

use std::collections::{BTreeMap, HashMap, HashSet};

use base64::Engine as _;
use blake2::{Blake2s256, Digest};
use serde_json::{json, Value};

use crate::data::{BookmarkOp, FlatBookmark, Folder, LocalParent, TreeBookmark};
use crate::order;
use crate::record::*;
use crate::replica::{Ctx, Entry, Replica};

/// Deeper folders are shown under "other": applications walk trees recursively.
const MAX_DEPTH: usize = 100;

/// The same bookmark found on two devices gets the same id.
fn derive_id(folder: bool, path: &[String], last: &str, taken: impl Fn(&str) -> bool) -> String {
    for n in 0u32.. {
        let mut h = Blake2s256::new();
        h.update([u8::from(folder)]);
        for p in path {
            h.update((p.len() as u64).to_le_bytes());
            h.update(p.as_bytes());
        }
        h.update((last.len() as u64).to_le_bytes());
        h.update(last.as_bytes());
        h.update(n.to_le_bytes());
        let digest = h.finalize();
        let short = digest.get(..16).unwrap_or_default();
        let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(short);
        if !taken(&id) {
            return id;
        }
    }
    unreachable!("2^32 bookmarks in one folder")
}

fn parent_str(f: &Folder) -> &str {
    match f {
        Folder::Bar => "bar",
        Folder::Other => "other",
        Folder::Id(id) => id,
    }
}

/// The records as a tree: every live record in exactly one folder.
pub(crate) struct View {
    pub parent: HashMap<String, Folder>,
    /// Ids in order.
    pub children: BTreeMap<Folder, Vec<String>>,
}

/// A record whose parent is missing or part of a loop is shown under "other";
/// the record itself is not changed.
pub(crate) fn view(replica: &Replica) -> View {
    let live: BTreeMap<&str, &Entry> = replica
        .collection(BOOKMARKS)
        .filter(|(_, e)| !e.r.deleted())
        .map(|(id, e)| (id.as_str(), e))
        .collect();
    let wanted = |id: &str| -> Folder {
        let Some(e) = live.get(id) else {
            return Folder::Other;
        };
        match e.r.str("parent") {
            "bar" => Folder::Bar,
            "other" => Folder::Other,
            p if live.get(p).is_some_and(|p| p.r.str("kind") == "folder") => {
                Folder::Id(p.to_string())
            }
            _ => Folder::Other,
        }
    };
    let mut parent: HashMap<String, Folder> = HashMap::new();
    let mut depth: HashMap<String, usize> = HashMap::new();
    for &start in live.keys() {
        // Walk up to something already placed, then place from the top down.
        let mut path: Vec<String> = Vec::new();
        let mut on_path: HashMap<String, usize> = HashMap::new();
        let mut cur = start.to_string();
        let mut looped = None;
        while !depth.contains_key(&cur) {
            on_path.insert(cur.clone(), path.len());
            path.push(cur.clone());
            match wanted(&cur) {
                Folder::Id(p) => {
                    if let Some(&i) = on_path.get(&p) {
                        looped = Some(i);
                        break;
                    }
                    cur = p;
                }
                _ => break,
            }
        }
        if let Some(i) = looped {
            for id in path.drain(i..) {
                parent.insert(id.clone(), Folder::Other);
                depth.insert(id, 1);
            }
        }
        while let Some(id) = path.pop() {
            let mut folder = wanted(&id);
            let mut d = match &folder {
                Folder::Id(p) => depth.get(p).copied().unwrap_or(0) + 1,
                _ => 1,
            };
            if d > MAX_DEPTH {
                folder = Folder::Other;
                d = 1;
            }
            parent.insert(id.clone(), folder);
            depth.insert(id, d);
        }
    }
    let mut children: BTreeMap<Folder, Vec<(&str, &str)>> = BTreeMap::new();
    for (&id, e) in &live {
        if let Some(folder) = parent.get(id) {
            children
                .entry(folder.clone())
                .or_default()
                .push((e.r.str("pos"), id));
        }
    }
    let children = children
        .into_iter()
        .map(|(f, mut list)| {
            list.sort();
            (f, list.into_iter().map(|(_, id)| id.to_string()).collect())
        })
        .collect();
    View { parent, children }
}

/// Which folder a row is in, by sync id.
fn local_folder(p: LocalParent, folders: &HashMap<i64, String>) -> Folder {
    match p {
        LocalParent::Bar => Folder::Bar,
        LocalParent::Other => Folder::Other,
        LocalParent::Key(k) => folders
            .get(&k)
            .map_or(Folder::Other, |id| Folder::Id(id.clone())),
    }
}

/// Rows that are synced. Others (javascript:, file:, overlong addresses) stay
/// on this device, but still count as present.
fn syncable(row: &TreeBookmark) -> bool {
    row.folder || web_url(&row.url)
}

/// Titles of the folders above a row, from the root down.
fn path_of(row: &TreeBookmark, rows: &HashMap<i64, &TreeBookmark>) -> Vec<String> {
    let mut path = Vec::new();
    let mut p = row.parent;
    while let LocalParent::Key(k) = p {
        let Some(folder) = rows.get(&k) else { break };
        path.push(clip(&folder.title, MAX_TITLE).to_string());
        p = folder.parent;
        if path.len() > MAX_DEPTH {
            break;
        }
    }
    path.push(
        if p == LocalParent::Bar {
            "bar"
        } else {
            "other"
        }
        .into(),
    );
    path.reverse();
    path
}

/// Record what the user did to a tree database since the last time. Gives
/// every row a sync id (returned in `rows`, with `Assign` steps for them).
pub(crate) fn scan_tree(
    replica: &mut Replica,
    ctx: Ctx,
    rows: &mut [TreeBookmark],
) -> Vec<BookmarkOp> {
    let by_key: HashMap<i64, &TreeBookmark> = rows.iter().map(|r| (r.key, r)).collect();
    // Stored ids first, so that a derived id never takes one of them.
    let mut used: HashSet<String> = HashSet::new();
    let mut ids: Vec<Option<String>> = rows
        .iter()
        .map(|r| {
            r.sync_id
                .as_ref()
                .filter(|id| valid_id(id) && used.insert((*id).clone()))
                .cloned()
        })
        .collect();
    let mut unknown: HashSet<String> = ids
        .iter()
        .flatten()
        .filter(|id| replica.get(BOOKMARKS, id).is_none())
        .cloned()
        .collect();
    let mut assign = Vec::new();
    for (row, id) in rows.iter().zip(ids.iter_mut()) {
        if id.is_none() {
            let last = if row.folder {
                clip(&row.title, MAX_TITLE)
            } else {
                &row.url
            };
            let new = derive_id(row.folder, &path_of(row, &by_key), last, |i| {
                used.contains(i)
            });
            used.insert(new.clone());
            assign.push(BookmarkOp::Assign {
                key: row.key,
                id: new.clone(),
            });
            *id = Some(new);
        }
    }
    for (row, id) in rows.iter_mut().zip(ids) {
        row.sync_id = id;
    }

    let folders: HashMap<i64, String> = rows
        .iter()
        .filter(|r| r.folder)
        .filter_map(|r| Some((r.key, r.sync_id.clone()?)))
        .collect();
    let seen = view(replica);
    let mut siblings: BTreeMap<Folder, Vec<&TreeBookmark>> = BTreeMap::new();
    for row in rows.iter().filter(|r| syncable(r)) {
        siblings
            .entry(local_folder(row.parent, &folders))
            .or_default()
            .push(row);
    }

    for (folder, list) in siblings {
        // What each row is, and the place it may keep.
        struct Item<'a> {
            row: &'a TreeBookmark,
            id: &'a str,
            pos: Option<String>,
            moved: bool,
        }
        let mut items = Vec::new();
        for row in list {
            let Some(id) = row.sync_id.as_deref() else {
                continue;
            };
            let entry = replica.get(BOOKMARKS, id);
            let live = entry.filter(|e| !e.r.deleted());
            // Newly found here but already known elsewhere: the record wins
            // and the plan brings the row up to date.
            if live.is_some_and(|e| !e.here) {
                continue;
            }
            let moved = live.is_none() || seen.parent.get(id) != Some(&folder);
            let pos = live
                .filter(|_| !moved)
                .map(|e| e.r.str("pos").to_string())
                .filter(|p| valid_pos(p));
            items.push(Item {
                row,
                id,
                pos,
                moved,
            });
        }

        let current: Vec<Option<(&str, &str)>> = items
            .iter()
            .map(|i| i.pos.as_deref().map(|p| (p, i.id)))
            .collect();
        let keys = keys_for(&current);
        for (item, pos) in items.iter().zip(keys) {
            let title = clip(&item.row.title, MAX_TITLE);
            let url = if item.row.folder {
                ""
            } else {
                item.row.url.as_str()
            };
            let kind = if item.row.folder { "folder" } else { "url" };
            let entry = replica.get(BOOKMARKS, item.id);
            let live = entry.filter(|e| !e.r.deleted());
            let parent = match live {
                Some(e) if !item.moved => e.r.str("parent").to_string(),
                _ => parent_str(&folder).to_string(),
            };
            let mut value = json!({"kind": kind, "parent": parent, "title": title, "url": url});
            if let (Value::Object(v), Some(pos)) = (&mut value, pos.or_else(|| item.pos.clone())) {
                v.insert("pos".into(), pos.into());
            }
            let changed = match live {
                Some(e) => ["kind", "parent", "title", "url", "pos"]
                    .iter()
                    .any(|f| value.get(*f).and_then(Value::as_str) != Some(e.r.str(f))),
                None => true,
            };
            if !changed {
                continue;
            }
            // Found before the first merge, or carrying an id from a sync whose
            // record was never saved: as old as possible.
            let stamp = match entry {
                None if unknown.remove(item.id) => Some(1),
                None if !replica.merged => Some(replica.base),
                _ => None,
            };
            replica.write(ctx, BOOKMARKS, item.id, value, stamp);
        }
    }

    // Only what this database is known to have had can have been deleted.
    let gone: Vec<String> = replica
        .collection(BOOKMARKS)
        .filter(|(id, e)| e.here && !e.r.deleted() && !used.contains(*id))
        .map(|(id, _)| id.clone())
        .collect();
    for id in gone {
        if replica.merged {
            replica.delete(ctx, BOOKMARKS, &id);
        } else {
            replica.remove(BOOKMARKS, &id);
        }
    }
    for id in &used {
        replica.set_here(BOOKMARKS, id, true);
    }
    assign
}

/// New position keys for siblings listed in the order the user has them.
/// `current[i]` is the key and id the row can keep, if any. Keeps as many as
/// possible (longest rising run) so that a move changes one record. `None` in
/// the result means "keep".
fn keys_for(current: &[Option<(&str, &str)>]) -> Vec<Option<String>> {
    let mut tails: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = vec![None; current.len()];
    for (i, item) in current.iter().enumerate() {
        let Some(item) = item else { continue };
        let at = tails.partition_point(|&t| current[t].as_ref().is_some_and(|c| c < item));
        before[i] = at.checked_sub(1).map(|a| tails[a]);
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut keep = vec![false; current.len()];
    let mut next = tails.last().copied();
    while let Some(i) = next {
        keep[i] = true;
        next = before[i];
    }

    let mut out: Vec<Option<String>> = vec![None; current.len()];
    let mut low: Option<String> = None;
    for i in 0..current.len() {
        if keep[i] {
            if let Some((pos, _)) = current[i] {
                // Two items can share a key (both added at one spot on two
                // devices); re-key those that nothing fits in front of.
                if low.as_deref().is_none_or(|l| l < pos) {
                    low = Some(pos.to_string());
                    continue;
                }
            }
            keep[i] = false;
        }
        let high = (i + 1..current.len())
            .filter(|&j| keep[j])
            .filter_map(|j| current[j].map(|c| c.0))
            .find(|&h| low.as_deref().is_none_or(|l| l < h));
        let key = order::between(low.as_deref(), high);
        low = Some(key.clone());
        out[i] = Some(key);
    }
    // Keys grow when items keep being squeezed into one spot: spread them out.
    if out.iter().flatten().any(|k| k.len() > order::MAX_KEY / 2) {
        let mut low: Option<String> = None;
        for slot in &mut out {
            let key = order::between(low.as_deref(), None);
            low = Some(key.clone());
            *slot = Some(key);
        }
    }
    out
}

/// The steps that make a scanned tree database match the records.
pub(crate) fn plan_tree(replica: &Replica, rows: &[TreeBookmark]) -> Vec<BookmarkOp> {
    let view = view(replica);
    let folders: HashMap<i64, String> = rows
        .iter()
        .filter(|r| r.folder)
        .filter_map(|r| Some((r.key, r.sync_id.clone()?)))
        .collect();
    let by_id: HashMap<&str, &TreeBookmark> = rows
        .iter()
        .filter_map(|r| Some((r.sync_id.as_deref()?, r)))
        .collect();
    let deletes: HashSet<&str> = by_id
        .iter()
        .filter(|(id, row)| {
            syncable(row) && replica.get(BOOKMARKS, id).is_some_and(|e| e.r.deleted())
        })
        .map(|(&id, _)| id)
        .collect();

    let mut ops = Vec::new();
    let mut live: Vec<(&String, &Entry)> = replica
        .collection(BOOKMARKS)
        .filter(|(_, e)| !e.r.deleted())
        .collect();
    live.sort_by_key(|(id, e)| (e.r.str("pos"), *id));
    for (id, e) in &live {
        let folder = e.r.str("kind") == "folder";
        let (title, url) = (e.r.str("title"), e.r.str("url"));
        match by_id.get(id.as_str()) {
            None => ops.push(BookmarkOp::Create {
                id: (*id).clone(),
                folder,
                title: title.into(),
                url: url.into(),
            }),
            Some(row) if row.folder == folder && syncable(row) => {
                if clip(&row.title, MAX_TITLE) != title || (!folder && row.url != url) {
                    ops.push(BookmarkOp::Update {
                        id: (*id).clone(),
                        title: title.into(),
                        url: url.into(),
                    });
                }
            }
            Some(_) => {}
        }
    }

    let mut desired = view.children;
    let mut current: BTreeMap<Folder, Vec<String>> = BTreeMap::new();
    let mut previous: HashMap<Folder, String> = HashMap::new();
    for row in rows {
        let Some(id) = row.sync_id.as_deref() else {
            continue;
        };
        if deletes.contains(id) {
            continue;
        }
        let folder = local_folder(row.parent, &folders);
        current.entry(folder.clone()).or_default().push(id.into());
        // Rows without a record stay where they are, after the same neighbour.
        if !view.parent.contains_key(id) {
            let target = match &folder {
                Folder::Id(f) if !view.parent.contains_key(f) => Folder::Other,
                f => f.clone(),
            };
            let list = desired.entry(target).or_default();
            let at = previous
                .get(&folder)
                .and_then(|p| list.iter().position(|i| i == p))
                .map_or(0, |i| i + 1);
            list.insert(at.min(list.len()), id.into());
        }
        previous.insert(folder, id.into());
    }
    for (folder, children) in desired {
        if current.get(&folder) != Some(&children) {
            ops.push(BookmarkOp::Arrange {
                parent: folder,
                children,
            });
        }
    }

    // Deepest first, so that deleting a folder never takes a row along.
    let by_key: HashMap<i64, &TreeBookmark> = rows.iter().map(|r| (r.key, r)).collect();
    let mut gone: Vec<(usize, &str)> = deletes
        .iter()
        .filter_map(|&id| Some((path_of(by_id.get(id)?, &by_key).len(), id)))
        .collect();
    gone.sort_by(|a, b| b.cmp(a));
    ops.extend(
        gone.into_iter()
            .map(|(_, id)| BookmarkOp::Delete { id: id.into() }),
    );
    ops
}

/// After a tree database has taken the plan it has every live record.
pub(crate) fn applied_tree(replica: &mut Replica) {
    for (key, e) in replica.entries.iter_mut() {
        if key.0 == BOOKMARKS {
            e.here = !e.r.deleted();
        }
    }
}

/// Live address records, grouped by address.
fn by_url(replica: &Replica) -> BTreeMap<String, Vec<(String, Entry)>> {
    let mut map: BTreeMap<String, Vec<(String, Entry)>> = BTreeMap::new();
    for (id, e) in replica.collection(BOOKMARKS) {
        if !e.r.deleted() && e.r.str("kind") == "url" {
            map.entry(e.r.str("url").into())
                .or_default()
                .push((id.clone(), e.clone()));
        }
    }
    map
}

/// The title a flat database shows for an address: that of the newest record.
fn shown_title(group: &[(String, Entry)]) -> &str {
    group
        .iter()
        .max_by(|a, b| compare(&a.1.r, &b.1.r))
        .map_or("", |(_, e)| e.r.str("title"))
}

/// Record what the user did to a flat database. Returns the addresses it has
/// that are recorded, for the plan.
pub(crate) fn scan_flat(replica: &mut Replica, ctx: Ctx, rows: &[FlatBookmark]) -> Vec<String> {
    let groups = by_url(replica);
    let mut present: BTreeMap<&str, &str> = BTreeMap::new();
    for row in rows.iter().filter(|r| web_url(&r.url)) {
        present.entry(&row.url).or_insert(&row.title);
    }
    let mut last = view(replica)
        .children
        .get(&Folder::Other)
        .and_then(|c| c.last())
        .and_then(|id| replica.get(BOOKMARKS, id))
        .map(|e| e.r.str("pos").to_string())
        .filter(|p| valid_pos(p));
    let mut recorded = Vec::new();
    for (&url, &title) in &present {
        let title = clip(title, MAX_TITLE);
        match groups.get(url) {
            Some(group) => {
                if group.iter().any(|(_, e)| e.here) && title != shown_title(group) {
                    for (id, _) in group {
                        replica.write(ctx, BOOKMARKS, id, json!({ "title": title }), None);
                    }
                }
                for (id, _) in group {
                    replica.set_here(BOOKMARKS, id, true);
                }
            }
            // Before the first merge new rows wait: the address is very likely
            // already bookmarked in some folder on the other device.
            None if !replica.merged => continue,
            None => {
                let id = derive_id(false, &["other".into()], url, |i| {
                    replica.get(BOOKMARKS, i).is_some_and(|e| !e.r.deleted())
                });
                let pos = order::between(last.as_deref(), None);
                last = Some(pos.clone());
                let value = json!({"kind": "url", "parent": "other", "title": title,
                                   "url": url, "pos": pos});
                replica.write(ctx, BOOKMARKS, &id, value, None);
                replica.set_here(BOOKMARKS, &id, true);
            }
        }
        recorded.push(url.to_string());
    }
    for (url, group) in groups {
        if present.contains_key(url.as_str()) {
            continue;
        }
        for (id, e) in group {
            if e.here && replica.merged {
                replica.delete(ctx, BOOKMARKS, &id);
            }
        }
    }
    recorded
}

/// The steps that make a flat database match the records.
pub(crate) fn plan_flat(
    replica: &Replica,
    rows: &[FlatBookmark],
    recorded: &[String],
) -> Vec<BookmarkOp> {
    let groups = by_url(replica);
    let mut have: HashMap<&str, &str> = HashMap::new();
    for row in rows {
        have.entry(&row.url).or_insert(&row.title);
    }
    let mut ops = Vec::new();
    for (url, group) in &groups {
        let title = shown_title(group);
        if have.get(url.as_str()).map(|t| clip(t, MAX_TITLE)) != Some(title) {
            ops.push(BookmarkOp::Put {
                url: url.clone(),
                title: title.into(),
            });
        }
    }
    ops.extend(
        recorded
            .iter()
            .filter(|u| !groups.contains_key(*u))
            .map(|u| BookmarkOp::Remove { url: u.clone() }),
    );
    ops
}

/// After a flat database has taken the plan it has every bookmarked address.
pub(crate) fn applied_flat(replica: &mut Replica) {
    for (key, e) in replica.entries.iter_mut() {
        if key.0 == BOOKMARKS {
            e.here = !e.r.deleted() && e.r.str("kind") == "url";
        }
    }
}
