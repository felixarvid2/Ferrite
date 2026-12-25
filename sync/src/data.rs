//! What the application hands to the engine and what it is asked to change.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Which collections a device takes part in (sent pages always do).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(default)]
pub struct Collections {
    pub bookmarks: bool,
    pub history: bool,
    pub tabs: bool,
    pub settings: bool,
}

impl Default for Collections {
    fn default() -> Self {
        Collections {
            bookmarks: true,
            history: true,
            tabs: true,
            settings: true,
        }
    }
}

/// The folder a row of a tree database is in.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LocalParent {
    Bar,
    Other,
    /// The `key` of a folder row.
    Key(i64),
}

/// A bookmark or folder row of a tree database (the desktop). The two root
/// folders are not rows here.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TreeBookmark {
    /// The application's own row id.
    pub key: i64,
    /// The stored sync id, if the row has one (column `sync_id`).
    pub sync_id: Option<String>,
    pub parent: LocalParent,
    pub folder: bool,
    pub title: String,
    /// Empty for folders.
    pub url: String,
}

/// A row of a flat database with one row per address (Android).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct FlatBookmark {
    pub url: String,
    pub title: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum Bookmarks {
    /// All rows. Siblings are listed in their order.
    Tree(Vec<TreeBookmark>),
    Flat(Vec<FlatBookmark>),
}

impl Default for Bookmarks {
    fn default() -> Self {
        Bookmarks::Tree(Vec::new())
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct HistoryItem {
    pub url: String,
    pub title: String,
    /// Time of the last visit, milliseconds since 1970.
    pub last: i64,
    pub count: i64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub url: String,
    pub title: String,
}

/// The application's data as it is now.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(default)]
pub struct Local {
    pub bookmarks: Bookmarks,
    /// The newest visits: at most 5000, from the last 90 days or more.
    pub history: Vec<HistoryItem>,
    /// Shared settings by key. Leave out keys this device does not have or
    /// cannot store exactly as given.
    pub settings: BTreeMap<String, Value>,
    /// This device's open tabs; never private or AI windows.
    pub tabs: Vec<Tab>,
}

/// A folder, by sync id or one of the two roots.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Folder {
    Bar,
    Other,
    Id(String),
}

/// One step of changing the bookmarks. Apply them in the order given; a row is
/// named by its sync id (after `Assign`). An id that is not there is skipped.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum BookmarkOp {
    /// Tree: store `id` as the sync id of the row `key`.
    Assign { key: i64, id: String },
    /// Tree: add a row with this sync id, anywhere (`Arrange` places it).
    Create {
        id: String,
        folder: bool,
        title: String,
        url: String,
    },
    /// Tree: change a row's title and address (empty for folders).
    Update {
        id: String,
        title: String,
        url: String,
    },
    /// Tree: these rows are the children of `parent`, in this order. Set each
    /// one's parent and position. Rows about to be deleted may be left in it.
    Arrange {
        parent: Folder,
        children: Vec<String>,
    },
    /// Tree: delete the row. Anything that had to be kept has been moved out.
    Delete { id: String },
    /// Flat: add the bookmark, or change the title of the one with this address.
    Put { url: String, title: String },
    /// Flat: delete the bookmark with this address.
    Remove { url: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum HistoryOp {
    /// Insert or overwrite the entry for this address with exactly these values.
    Put(HistoryItem),
    Remove {
        url: String,
    },
}

/// What the application must change, in one transaction.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub bookmarks: Vec<BookmarkOp>,
    pub history: Vec<HistoryOp>,
    /// Settings with their new values; ignore keys you do not know.
    pub settings: BTreeMap<String, Value>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.bookmarks.is_empty() && self.history.is_empty() && self.settings.is_empty()
    }
}

/// A page another device sent here.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SentPage {
    /// The sending device's id.
    pub from: String,
    pub url: String,
    pub title: String,
    /// When it was sent, milliseconds since 1970.
    pub at: i64,
}

/// The last known open tabs of another device.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct DeviceTabs {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub at: i64,
    pub tabs: Vec<Tab>,
}
