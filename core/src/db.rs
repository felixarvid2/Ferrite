//! SQLite storage: connection setup, schema and migrations.

use std::path::Path;

use anyhow::Context;
use rusqlite::{Connection, OpenFlags};

const SCHEMA_V1: &str = "
CREATE TABLE history_urls (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL DEFAULT '',
    visit_count INTEGER NOT NULL DEFAULT 0,
    last_visit INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_history_urls_last_visit ON history_urls(last_visit);
CREATE TABLE history_visits (
    id INTEGER PRIMARY KEY,
    url_id INTEGER NOT NULL REFERENCES history_urls(id) ON DELETE CASCADE,
    visited_at INTEGER NOT NULL
);
CREATE INDEX idx_history_visits_url ON history_visits(url_id);
CREATE INDEX idx_history_visits_at ON history_visits(visited_at);
CREATE TABLE bookmarks (
    id INTEGER PRIMARY KEY,
    parent_id INTEGER REFERENCES bookmarks(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('folder', 'url')),
    title TEXT NOT NULL DEFAULT '',
    url TEXT,
    position INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_bookmarks_parent ON bookmarks(parent_id, position);
CREATE TABLE permissions (
    origin TEXT NOT NULL,
    permission TEXT NOT NULL,
    decision TEXT NOT NULL CHECK (decision IN ('allow', 'block')),
    updated_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (origin, permission)
);
CREATE TABLE downloads (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL,
    path TEXT NOT NULL DEFAULT '',
    file_name TEXT NOT NULL DEFAULT '',
    mime_type TEXT NOT NULL DEFAULT '',
    total_bytes INTEGER NOT NULL DEFAULT 0,
    received_bytes INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL,
    started_at INTEGER NOT NULL DEFAULT 0,
    finished_at INTEGER
);
INSERT INTO bookmarks (id, parent_id, kind, title, position, created_at)
    VALUES (1, NULL, 'folder', 'Bookmarks bar', 0, 0);
INSERT INTO bookmarks (id, parent_id, kind, title, position, created_at)
    VALUES (2, NULL, 'folder', 'Other bookmarks', 1, 0);
";

/// Sync (see `sync_data`): bookmarks keep an id that other devices know them
/// by, and the database has a random id of its own.
const SCHEMA_V2: &str = "
ALTER TABLE bookmarks ADD COLUMN sync_id TEXT;
CREATE UNIQUE INDEX idx_bookmarks_sync ON bookmarks(sync_id);
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
INSERT INTO meta (key, value) VALUES ('instance_id', lower(hex(randomblob(16))));
";

const LATEST_VERSION: i64 = 2;

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(path: &Path) -> anyhow::Result<Database> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening database {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    /// A further connection to a database that [`Database::open`] has opened,
    /// for another thread. Nothing is created, migrated or cleaned up: a
    /// download in progress stays in progress.
    pub fn attach(path: &Path) -> anyhow::Result<Database> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)
            .with_context(|| format!("opening database {}", path.display()))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let db = Database { conn };
        let version = db.version()?;
        if version != LATEST_VERSION {
            anyhow::bail!("database version {version} is not {LATEST_VERSION}");
        }
        Ok(db)
    }

    pub fn open_in_memory() -> anyhow::Result<Database> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> anyhow::Result<Database> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let db = Database { conn };
        db.migrate()?;
        // Downloads still in progress belong to a previous run that did not finish them.
        db.conn.execute(
            "UPDATE downloads SET state = 'interrupted' WHERE state = 'in_progress'",
            [],
        )?;
        Ok(db)
    }

    fn version(&self) -> anyhow::Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    fn migrate(&self) -> anyhow::Result<()> {
        let version = self.version()?;
        if version > LATEST_VERSION {
            anyhow::bail!("database version {version} is newer than supported {LATEST_VERSION}");
        }
        if version < 1 {
            let tx = self.conn.unchecked_transaction()?;
            tx.execute_batch(SCHEMA_V1)?;
            tx.pragma_update(None, "user_version", 1)?;
            tx.commit()?;
        }
        if version < 2 {
            let tx = self.conn.unchecked_transaction()?;
            tx.execute_batch(SCHEMA_V2)?;
            tx.pragma_update(None, "user_version", 2)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// Escape `%`, `_` and `\` for use in a `LIKE ... ESCAPE '\'` pattern, wrapped in `%...%`.
pub(crate) fn like_contains(query: &str) -> String {
    let mut s = String::with_capacity(query.len() + 2);
    s.push('%');
    for c in query.chars() {
        if matches!(c, '%' | '_' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('%');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_roots_and_version() {
        let db = Database::open_in_memory().unwrap();
        let titles: Vec<String> = db
            .conn()
            .prepare("SELECT title FROM bookmarks ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(titles, ["Bookmarks bar", "Other bookmarks"]);
        let v: i64 = db
            .conn()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, LATEST_VERSION);
    }

    #[test]
    fn a_version_1_database_is_migrated_and_keeps_its_data() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("old.sqlite");
        {
            // As Ferrite 0.6 made it.
            let conn = Connection::open(&p).unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute_batch(
                "INSERT INTO bookmarks (parent_id, kind, title, url, position)
                     VALUES (1, 'url', 'kept', 'https://kept.example/', 0);
                 INSERT INTO history_urls (url, title, visit_count, last_visit)
                     VALUES ('https://kept.example/', 'kept', 1, 5);",
            )
            .unwrap();
        }
        assert!(Database::attach(&p).is_err(), "not migrated by attach");
        let db = Database::open(&p).unwrap();
        assert_eq!(db.version().unwrap(), 2);
        assert_eq!(db.bookmark_children(1).unwrap()[0].title, "kept");
        let id = |db: &Database| -> String {
            db.conn()
                .query_row(
                    "SELECT value FROM meta WHERE key = 'instance_id'",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let first = id(&db);
        assert_eq!(first.len(), 32);
        // Many rows without a sync id, but no two with the same one.
        db.add_bookmark(1, "b", "https://b.example/").unwrap();
        db.conn()
            .execute("UPDATE bookmarks SET sync_id = 'x' WHERE title = 'b'", [])
            .unwrap();
        assert!(db
            .conn()
            .execute(
                "UPDATE bookmarks SET sync_id = 'x' WHERE title = 'kept'",
                []
            )
            .is_err());
        drop(db);
        assert_eq!(id(&Database::open(&p).unwrap()), first);
        // Another database, another id.
        let other = Database::open(&dir.path().join("new.sqlite")).unwrap();
        assert_ne!(id(&other), first);
    }

    #[test]
    fn attach_leaves_downloads_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f.sqlite");
        assert!(Database::attach(&p).is_err());
        assert!(!p.exists());
        let db = Database::open(&p).unwrap();
        db.conn()
            .execute(
                "INSERT INTO downloads (url, state) VALUES ('https://a.example/', 'in_progress')",
                [],
            )
            .unwrap();
        let other = Database::attach(&p).unwrap();
        let state: String = other
            .conn()
            .query_row("SELECT state FROM downloads", [], |r| r.get(0))
            .unwrap();
        assert_eq!(state, "in_progress");
    }

    #[test]
    fn reopen_file_keeps_data_and_does_not_reseed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x/ferrite.sqlite");
        {
            let db = Database::open(&p).unwrap();
            db.add_bookmark(1, "a", "https://a.com/").unwrap();
            let mode: String = db
                .conn()
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
        }
        let db = Database::open(&p).unwrap();
        assert_eq!(db.bookmark_children(1).unwrap().len(), 1);
        assert_eq!(db.bookmark_tree().unwrap().len(), 2);
    }
}
