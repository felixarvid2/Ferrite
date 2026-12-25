//! The browser's side of sync (`ferrite-sync`, design in `docs/SYNC.md`):
//! reading the database into what the engine compares, carrying out the
//! changes it asks for, and the [`Host`] that does both.
//!
//! The engine calls its host with its own lock held, so the host never waits
//! for the thread that owns the browser's state: it has a database connection
//! of its own, and gets open tabs and settings as a [`Snapshot`] that the
//! browser keeps up to date.
//!
//! History from another device has a visit count but no list of visits. An
//! entry written here gets one visit, at the time of the last one (the count
//! is stored as it is), so that the History page shows it and removing it
//! works; earlier visits made here are kept.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result};
use ferrite_sync::{
    BookmarkOp, Bookmarks, Changes, Collections, Folder, HistoryItem, HistoryOp, Host, Local,
    LocalParent, SentPage, Status, Tab, TreeBookmark,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::Value;

use crate::bookmarks::{BOOKMARKS_BAR, OTHER_BOOKMARKS};
use crate::db::Database;
use crate::settings::Settings;

/// The settings that devices share (`docs/SYNC.md`); they are fields of
/// [`Settings`] with the same names.
pub const SHARED_SETTINGS: [&str; 8] = [
    "search_engine",
    "custom_search_url",
    "homepage",
    "adblock_enabled",
    "adblock_exceptions",
    "send_do_not_track",
    "theme",
    "color_theme",
];

/// Did the search engine, the home page or ad blocking change between two
/// results of [`shared_settings`]? The user is told when another device did.
pub fn changes_browsing(before: &BTreeMap<String, Value>, after: &BTreeMap<String, Value>) -> bool {
    [
        "search_engine",
        "custom_search_url",
        "homepage",
        "adblock_enabled",
        "adblock_exceptions",
    ]
    .iter()
    .any(|&k| before.get(k) != after.get(k))
}

const HISTORY_DAYS_MS: i64 = 90 * 24 * 3600 * 1000;
const HISTORY_MAX: i64 = 5000;

pub fn shared_settings(settings: &Settings) -> BTreeMap<String, Value> {
    let all = serde_json::to_value(settings).unwrap_or_default();
    SHARED_SETTINGS
        .iter()
        .filter_map(|&k| Some((k.to_string(), all.get(k)?.clone())))
        .collect()
}

/// All bookmarks and folders but the two roots, siblings in their order.
pub fn bookmarks(db: &Database) -> Result<Vec<TreeBookmark>> {
    let mut stmt = db.conn().prepare(
        "SELECT id, sync_id, parent_id, kind, title, url FROM bookmarks
         WHERE parent_id IS NOT NULL ORDER BY parent_id, position, id",
    )?;
    let rows = stmt.query_map([], |r| {
        let parent: i64 = r.get(2)?;
        let folder = r.get::<_, String>(3)? == "folder";
        Ok(TreeBookmark {
            key: r.get(0)?,
            sync_id: r.get(1)?,
            parent: match parent {
                BOOKMARKS_BAR => LocalParent::Bar,
                OTHER_BOOKMARKS => LocalParent::Other,
                key => LocalParent::Key(key),
            },
            folder,
            title: r.get(4)?,
            url: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The newest web addresses visited in the last 90 days.
pub fn history(db: &Database, now: i64) -> Result<Vec<HistoryItem>> {
    let mut stmt = db.conn().prepare(
        "SELECT url, title, last_visit, visit_count FROM history_urls
         WHERE last_visit >= ?1 AND (url LIKE 'http:%' OR url LIKE 'https:%')
         ORDER BY last_visit DESC, url LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![now - HISTORY_DAYS_MS, HISTORY_MAX], |r| {
        Ok(HistoryItem {
            url: r.get(0)?,
            title: r.get(1)?,
            last: r.get(2)?,
            count: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Make the bookmark and history changes, all or none. Settings are not in the
/// database.
pub fn apply(db: &Database, changes: &Changes) -> Result<()> {
    // Immediate: a transaction that first reads could not take the write lock
    // later if the browser wrote something in between.
    let tx = Transaction::new_unchecked(db.conn(), TransactionBehavior::Immediate)?;
    if !changes.bookmarks.is_empty() {
        apply_bookmarks(&tx, &changes.bookmarks)?;
    }
    for op in &changes.history {
        apply_history(&tx, op)?;
    }
    tx.commit().context("applying synced changes")
}

/// Row id and whether it is a folder, by sync id. Never a root.
fn row(conn: &Connection, id: &str) -> Result<Option<(i64, bool)>> {
    Ok(conn
        .query_row(
            "SELECT id, kind = 'folder' FROM bookmarks
             WHERE sync_id = ?1 AND parent_id IS NOT NULL",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

fn parent_of(conn: &Connection, key: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT parent_id FROM bookmarks WHERE id = ?1",
            [key],
            |r| r.get(0),
        )
        .optional()?
        .flatten())
}

const END_OF: &str = "(SELECT COALESCE(MAX(position) + 1, 0) FROM bookmarks WHERE parent_id = ?1)";

fn apply_bookmarks(conn: &Connection, ops: &[BookmarkOp]) -> Result<()> {
    // Folders whose children were moved or removed: renumbered at the end.
    let mut touched: HashSet<i64> = HashSet::new();
    for op in ops {
        match op {
            BookmarkOp::Assign { key, id } => {
                conn.execute(
                    "UPDATE bookmarks SET sync_id = NULL WHERE sync_id = ?1 AND id <> ?2",
                    params![id, key],
                )?;
                conn.execute(
                    "UPDATE bookmarks SET sync_id = ?2 WHERE id = ?1 AND parent_id IS NOT NULL",
                    params![key, id],
                )?;
            }
            BookmarkOp::Create {
                id,
                folder,
                title,
                url,
            } => {
                if row(conn, id)?.is_some() {
                    continue;
                }
                let kind = if *folder { "folder" } else { "url" };
                conn.execute(
                    &format!(
                        "INSERT INTO bookmarks
                             (parent_id, kind, title, url, position, created_at, sync_id)
                         VALUES (?1, ?2, ?3, ?4, {END_OF}, ?5, ?6)"
                    ),
                    params![
                        OTHER_BOOKMARKS,
                        kind,
                        title,
                        (!folder).then_some(url),
                        crate::now_ms(),
                        id
                    ],
                )?;
                touched.insert(OTHER_BOOKMARKS);
            }
            BookmarkOp::Update { id, title, url } => {
                conn.execute(
                    "UPDATE bookmarks SET title = ?2,
                         url = CASE kind WHEN 'url' THEN ?3 ELSE NULL END
                     WHERE sync_id = ?1 AND parent_id IS NOT NULL",
                    params![id, title, url],
                )?;
            }
            BookmarkOp::Arrange { parent, children } => {
                let parent = match parent {
                    Folder::Bar => BOOKMARKS_BAR,
                    Folder::Other => OTHER_BOOKMARKS,
                    Folder::Id(id) => match row(conn, id)? {
                        Some((key, true)) => key,
                        _ => continue,
                    },
                };
                for (position, id) in children.iter().enumerate() {
                    let Some((key, _)) = row(conn, id)? else {
                        continue;
                    };
                    if key == parent {
                        continue;
                    }
                    touched.extend(parent_of(conn, key)?);
                    conn.execute(
                        "UPDATE bookmarks SET parent_id = ?2, position = ?3 WHERE id = ?1",
                        params![key, parent, position as i64],
                    )?;
                }
                touched.insert(parent);
            }
            BookmarkOp::Delete { id } => {
                let Some((key, _)) = row(conn, id)? else {
                    continue;
                };
                // What is still inside was added while this was worked out:
                // keep it.
                conn.execute(
                    &format!(
                        "UPDATE bookmarks SET parent_id = ?1, position = {END_OF}
                         WHERE parent_id = ?2"
                    ),
                    params![OTHER_BOOKMARKS, key],
                )?;
                touched.extend(parent_of(conn, key)?);
                touched.insert(OTHER_BOOKMARKS);
                conn.execute("DELETE FROM bookmarks WHERE id = ?1", [key])?;
            }
            // For flat databases.
            BookmarkOp::Put { .. } | BookmarkOp::Remove { .. } => {}
        }
    }
    touched.extend(break_loops(conn)?);
    for parent in touched {
        renumber(conn, parent)?;
    }
    Ok(())
}

/// A folder moved here while the engine moved its new parent into it would
/// leave both outside the tree. Put a loop's folder under "other".
fn break_loops(conn: &Connection) -> Result<Option<i64>> {
    let parents: HashMap<i64, Option<i64>> = conn
        .prepare("SELECT id, parent_id FROM bookmarks")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut fine: HashSet<i64> = HashSet::new();
    let mut cut: HashSet<i64> = HashSet::new();
    for &start in parents.keys() {
        let mut path = HashSet::new();
        let mut at = start;
        while !fine.contains(&at) && !cut.contains(&at) {
            if !path.insert(at) {
                cut.insert(at);
                break;
            }
            match parents.get(&at) {
                Some(Some(parent)) => at = *parent,
                _ => break,
            }
        }
        fine.extend(path);
    }
    for key in &cut {
        conn.execute(
            "UPDATE bookmarks SET parent_id = ?2 WHERE id = ?1",
            params![key, OTHER_BOOKMARKS],
        )?;
    }
    Ok((!cut.is_empty()).then_some(OTHER_BOOKMARKS))
}

fn renumber(conn: &Connection, parent: i64) -> Result<()> {
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM bookmarks WHERE parent_id = ?1 ORDER BY position, id")?
        .query_map([parent], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for (position, id) in ids.iter().enumerate() {
        conn.execute(
            "UPDATE bookmarks SET position = ?2 WHERE id = ?1",
            params![id, position as i64],
        )?;
    }
    Ok(())
}

fn apply_history(conn: &Connection, op: &HistoryOp) -> Result<()> {
    match op {
        HistoryOp::Put(h) => {
            let id: i64 = conn.query_row(
                "INSERT INTO history_urls (url, title, visit_count, last_visit)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(url) DO UPDATE SET title = excluded.title,
                     visit_count = excluded.visit_count, last_visit = excluded.last_visit
                 RETURNING id",
                params![h.url, h.title, h.count, h.last],
                |r| r.get(0),
            )?;
            // The newest visit is the last one.
            conn.execute(
                "DELETE FROM history_visits WHERE url_id = ?1 AND visited_at > ?2",
                params![id, h.last],
            )?;
            conn.execute(
                "INSERT INTO history_visits (url_id, visited_at) SELECT ?1, ?2
                 WHERE NOT EXISTS
                     (SELECT 1 FROM history_visits WHERE url_id = ?1 AND visited_at = ?2)",
                params![id, h.last],
            )?;
        }
        HistoryOp::Remove { url } => {
            conn.execute("DELETE FROM history_urls WHERE url = ?1", [url])?;
        }
    }
    Ok(())
}

/// The id the engine knows this database by: the random one stored in it,
/// with the file's number. A copy put back over a lost database has the old
/// stored id but is another file, and must not delete what it lacks.
fn instance(db: &Database, path: &Path) -> Result<String> {
    let id: String = db.conn().query_row(
        "SELECT value FROM meta WHERE key = 'instance_id'",
        [],
        |r| r.get(0),
    )?;
    #[cfg(unix)]
    let file = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(path)?);
    #[cfg(not(unix))]
    let file = 0;
    Ok(format!("{id}-{file}"))
}

/// What the browser has that is not in the database. The thread that owns the
/// browser's state writes it, the engine's threads read it.
#[derive(Default)]
pub struct Snapshot {
    tabs: Vec<Tab>,
    /// The shared settings as the browser has them.
    settings: BTreeMap<String, Value>,
    /// Values from another device that the browser has not taken over yet.
    incoming: BTreeMap<String, Value>,
}

impl Snapshot {
    /// The open tabs now. Returns whether they differ from before.
    pub fn set_tabs(&mut self, tabs: Vec<Tab>) -> bool {
        let changed = self.tabs != tabs;
        self.tabs = tabs;
        changed
    }

    /// The settings now. One that was waiting is done with when the browser
    /// has its value, or the user has chosen another. Returns whether any
    /// shared setting differs.
    pub fn set_settings(&mut self, settings: &Settings) -> bool {
        let now = shared_settings(settings);
        if now == self.settings {
            return false;
        }
        let before = std::mem::replace(&mut self.settings, now);
        self.incoming.retain(|k, v| {
            before.get(k) == self.settings.get(k) && self.settings.get(k) != Some(v)
        });
        true
    }

    /// The settings another device changed, for the browser to take over and
    /// report with [`Snapshot::set_settings`]. Until then they stand for ours,
    /// so that the engine does not send the old values back.
    pub fn incoming(&self) -> BTreeMap<String, Value> {
        self.incoming.clone()
    }

    fn settings(&self) -> BTreeMap<String, Value> {
        let mut all = self.settings.clone();
        all.extend(self.incoming.clone());
        all
    }
}

/// Which parts [`Events::applied`] changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Applied {
    pub bookmarks: bool,
    pub history: bool,
    pub settings: bool,
}

/// What the browser hears from sync. Called on the engine's threads: hand over
/// and return, never wait.
pub trait Events: Send + Sync {
    fn applied(&self, what: Applied);
    fn received(&self, pages: Vec<SentPage>);
    fn status(&self, status: Status);
}

pub struct DbHost {
    path: PathBuf,
    db: Mutex<Database>,
    snapshot: Arc<Mutex<Snapshot>>,
    events: Box<dyn Events>,
}

impl DbHost {
    /// `path` is a database that the browser has open already.
    pub fn new(
        path: &Path,
        snapshot: Arc<Mutex<Snapshot>>,
        events: Box<dyn Events>,
    ) -> Result<DbHost> {
        Ok(DbHost {
            path: path.to_path_buf(),
            db: Mutex::new(Database::attach(path)?),
            snapshot,
            events,
        })
    }

    fn db(&self) -> MutexGuard<'_, Database> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn snapshot(&self) -> MutexGuard<'_, Snapshot> {
        self.snapshot.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Host for DbHost {
    fn instance(&self) -> Result<String> {
        instance(&self.db(), &self.path)
    }

    fn local(&self, want: Collections) -> Result<Local> {
        let mut local = Local::default();
        {
            let db = self.db();
            // One view of the database for both.
            let _read = db.conn().unchecked_transaction()?;
            if want.bookmarks {
                local.bookmarks = Bookmarks::Tree(bookmarks(&db)?);
            }
            if want.history {
                local.history = history(&db, crate::now_ms())?;
            }
        }
        let snapshot = self.snapshot();
        local.settings = snapshot.settings();
        local.tabs = snapshot.tabs.clone();
        Ok(local)
    }

    fn apply(&self, changes: &Changes) -> Result<()> {
        if !changes.bookmarks.is_empty() || !changes.history.is_empty() {
            apply(&self.db(), changes)?;
        }
        self.snapshot().incoming.extend(changes.settings.clone());
        self.events.applied(Applied {
            bookmarks: !changes.bookmarks.is_empty(),
            history: !changes.history.is_empty(),
            settings: !changes.settings.is_empty(),
        });
        Ok(())
    }

    fn received(&self, pages: Vec<SentPage>) {
        self.events.received(pages);
    }

    fn status(&self, status: Status) {
        self.events.status(status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn create(id: &str, folder: bool, title: &str) -> BookmarkOp {
        BookmarkOp::Create {
            id: id.into(),
            folder,
            title: title.into(),
            url: if folder {
                String::new()
            } else {
                format!("https://{title}.example/")
            },
        }
    }

    fn arrange(parent: Folder, children: &[&str]) -> BookmarkOp {
        BookmarkOp::Arrange {
            parent,
            children: children.iter().map(|c| c.to_string()).collect(),
        }
    }

    fn titles(db: &Database, parent: i64) -> Vec<String> {
        let kids = db.bookmark_children(parent).unwrap();
        for (i, k) in kids.iter().enumerate() {
            assert_eq!(k.position, i as i64, "positions are gapless");
        }
        kids.into_iter().map(|b| b.title).collect()
    }

    fn changes(bookmarks: Vec<BookmarkOp>) -> Changes {
        Changes {
            bookmarks,
            ..Changes::default()
        }
    }

    fn key(db: &Database, id: &str) -> i64 {
        row(db.conn(), id).unwrap().unwrap().0
    }

    #[test]
    fn bookmarks_are_created_arranged_updated_and_deleted() {
        let db = Database::open_in_memory().unwrap();
        let old = db
            .add_bookmark(BOOKMARKS_BAR, "old", "https://old.example/")
            .unwrap();
        apply(
            &db,
            &changes(vec![
                BookmarkOp::Assign {
                    key: old,
                    id: "o".into(),
                },
                create("f", true, "folder"),
                create("a", false, "a"),
                create("b", false, "b"),
                arrange(Folder::Bar, &["f", "o", "missing"]),
                arrange(Folder::Id("f".into()), &["b", "a"]),
            ]),
        )
        .unwrap();
        assert_eq!(titles(&db, BOOKMARKS_BAR), ["folder", "old"]);
        let f = key(&db, "f");
        assert_eq!(titles(&db, f), ["b", "a"]);
        assert!(titles(&db, OTHER_BOOKMARKS).is_empty());
        let rows = bookmarks(&db).unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows
            .iter()
            .any(|r| r.sync_id.as_deref() == Some("a") && r.parent == LocalParent::Key(f)));

        apply(
            &db,
            &changes(vec![
                BookmarkOp::Update {
                    id: "a".into(),
                    title: "A".into(),
                    url: "https://new.example/".into(),
                },
                BookmarkOp::Update {
                    id: "f".into(),
                    title: "F".into(),
                    url: String::new(),
                },
                arrange(Folder::Bar, &["o", "f"]),
                BookmarkOp::Delete { id: "b".into() },
                BookmarkOp::Delete { id: "gone".into() },
            ]),
        )
        .unwrap();
        assert_eq!(titles(&db, BOOKMARKS_BAR), ["old", "F"]);
        let inside = db.bookmark_children(f).unwrap();
        assert_eq!(inside.len(), 1);
        assert_eq!(inside[0].url.as_deref(), Some("https://new.example/"));
        assert_eq!(db.bookmark_children(BOOKMARKS_BAR).unwrap()[1].url, None);
    }

    #[test]
    fn a_deleted_folder_takes_nothing_unexpected_along() {
        let db = Database::open_in_memory().unwrap();
        apply(&db, &changes(vec![create("f", true, "f")])).unwrap();
        // Added by the user after the engine looked.
        let f = key(&db, "f");
        db.add_bookmark(f, "new", "https://new.example/").unwrap();
        apply(&db, &changes(vec![BookmarkOp::Delete { id: "f".into() }])).unwrap();
        assert_eq!(titles(&db, OTHER_BOOKMARKS), ["new"]);
    }

    #[test]
    fn folders_moved_into_each_other_stay_in_the_tree() {
        let db = Database::open_in_memory().unwrap();
        apply(
            &db,
            &changes(vec![
                create("a", true, "a"),
                create("b", true, "b"),
                arrange(Folder::Bar, &["a", "b"]),
            ]),
        )
        .unwrap();
        db.move_bookmark(key(&db, "a"), key(&db, "b"), 0).unwrap();
        apply(&db, &changes(vec![arrange(Folder::Id("a".into()), &["b"])])).unwrap();
        fn count(nodes: &[crate::bookmarks::BookmarkNode]) -> usize {
            nodes.iter().map(|n| 1 + count(&n.children)).sum()
        }
        assert_eq!(count(&db.bookmark_tree().unwrap()), 4);
    }

    #[test]
    fn a_failed_change_changes_nothing() {
        let db = Database::open_in_memory().unwrap();
        db.conn()
            .execute_batch("DROP TABLE history_visits")
            .unwrap();
        let mut all = changes(vec![create("a", false, "a")]);
        all.history.push(HistoryOp::Put(HistoryItem {
            url: "https://a.example/".into(),
            title: "a".into(),
            last: 1,
            count: 1,
        }));
        assert!(apply(&db, &all).is_err());
        assert!(bookmarks(&db).unwrap().is_empty());
    }

    #[test]
    fn history_is_stored_exactly_and_stays_usable() {
        let db = Database::open_in_memory().unwrap();
        let now = crate::now_ms();
        let url = "https://h.example/";
        db.record_visit(url, "local", now - 5000).unwrap();
        let put = |title: &str, last, count| Changes {
            history: vec![HistoryOp::Put(HistoryItem {
                url: url.into(),
                title: title.into(),
                last,
                count,
            })],
            ..Changes::default()
        };
        apply(&db, &put("theirs", now - 1000, 40)).unwrap();
        assert_eq!(
            history(&db, now).unwrap(),
            [HistoryItem {
                url: url.into(),
                title: "theirs".into(),
                last: now - 1000,
                count: 40
            }]
        );
        let visits = db.search_history("", 10).unwrap();
        assert_eq!(
            visits.iter().map(|v| v.visited_at).collect::<Vec<_>>(),
            [now - 1000, now - 5000]
        );
        // Again: no second visit.
        apply(&db, &put("theirs", now - 1000, 41)).unwrap();
        assert_eq!(db.search_history("", 10).unwrap().len(), 2);
        // Removing one visit lowers the count by one.
        db.delete_visit(visits[0].id).unwrap();
        let after = history(&db, now).unwrap();
        assert_eq!((after[0].count, after[0].last), (40, now - 5000));
        // An older last visit than what is here.
        apply(&db, &put("t", now - 9000, 2)).unwrap();
        assert_eq!(db.search_history("", 10).unwrap().len(), 1);
        assert_eq!(history(&db, now).unwrap()[0].last, now - 9000);
        apply(
            &db,
            &Changes {
                history: vec![HistoryOp::Remove { url: url.into() }],
                ..Changes::default()
            },
        )
        .unwrap();
        assert!(db.search_history("", 10).unwrap().is_empty());
    }

    #[test]
    fn history_is_limited_to_recent_web_pages() {
        let db = Database::open_in_memory().unwrap();
        let now = crate::now_ms();
        db.record_visit("https://new.example/", "n", now).unwrap();
        db.record_visit("file:///tmp/x", "f", now).unwrap();
        db.record_visit("https://old.example/", "o", now - HISTORY_DAYS_MS - 1)
            .unwrap();
        let urls: Vec<String> = history(&db, now)
            .unwrap()
            .into_iter()
            .map(|h| h.url)
            .collect();
        assert_eq!(urls, ["https://new.example/"]);
    }

    #[test]
    fn shared_settings_round_trip() {
        let mine = Settings::default();
        let shared = shared_settings(&mine);
        assert_eq!(shared.len(), SHARED_SETTINGS.len());
        assert_eq!(shared["theme"], json!("dark"));
        assert_eq!(shared["color_theme"], json!("default"));
        assert!(!shared.contains_key("download_dir"));
        let mut theirs = Settings::default();
        theirs
            .apply_patch(&json!({"theme": "light", "color_theme": "green",
                "adblock_exceptions": ["a.com"], "search_engine": "duckduckgo"}))
            .unwrap();
        let mut taken = mine.clone();
        taken.apply_patch(&json!(shared_settings(&theirs))).unwrap();
        assert_eq!(shared_settings(&taken), shared_settings(&theirs));
    }

    #[test]
    fn search_homepage_and_blocking_changes_are_told() {
        let before = shared_settings(&Settings::default());
        assert!(!changes_browsing(&before, &before));
        for (patch, told) in [
            (json!({"search_engine": "duckduckgo"}), true),
            (json!({"homepage": "https://h.example/"}), true),
            (json!({"adblock_enabled": false}), true),
            (json!({"adblock_exceptions": ["a.com"]}), true),
            (json!({"theme": "light", "send_do_not_track": true}), false),
        ] {
            let mut after = Settings::default();
            after.apply_patch(&patch).unwrap();
            let after = shared_settings(&after);
            assert_eq!(changes_browsing(&before, &after), told, "{patch}");
        }
    }

    #[test]
    fn incoming_settings_are_shown_until_taken_and_the_user_wins() {
        let mut settings = Settings::default();
        let mut snapshot = Snapshot::default();
        assert!(snapshot.set_settings(&settings));
        assert!(!snapshot.set_settings(&settings));
        snapshot.incoming.insert("theme".into(), json!("light"));
        snapshot
            .incoming
            .insert("homepage".into(), json!("https://theirs.example/"));
        // The engine must see them at once, or it would send ours back.
        assert_eq!(snapshot.settings()["theme"], json!("light"));
        // The user changes one of them before the browser has taken it.
        settings.homepage = "https://mine.example/".into();
        snapshot.set_settings(&settings);
        assert_eq!(snapshot.incoming().keys().collect::<Vec<_>>(), ["theme"]);
        assert_eq!(
            snapshot.settings()["homepage"],
            json!("https://mine.example/")
        );
        // Taking another setting over first leaves it waiting.
        settings.send_do_not_track = true;
        snapshot.set_settings(&settings);
        assert_eq!(snapshot.settings()["theme"], json!("light"));
        settings.theme = crate::settings::Theme::Light;
        snapshot.set_settings(&settings);
        assert!(snapshot.incoming().is_empty());
    }
}
