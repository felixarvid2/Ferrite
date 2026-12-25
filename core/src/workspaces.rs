//! Workspaces ("Work", "School"…): the list, saved as `workspaces.json`.
//! Which tabs a window has in each of them is the browser's business.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::i18n::{tf, tr};

/// The workspace that is always there and cannot be deleted.
pub const DEFAULT_ID: u32 = 1;

pub const MAX_NAME: usize = 40;
pub const MAX_WORKSPACES: usize = 32;

/// Colour names of workspaces and tab groups; the UI has the colours.
pub const COLORS: [&str; 8] = [
    "grey", "blue", "green", "amber", "red", "pink", "purple", "teal",
];

/// One of [`COLORS`] as shown to the user.
pub fn color_label(color: &str) -> String {
    let label = match color {
        "grey" => tr("Grey"),
        "blue" => tr("Blue"),
        "green" => tr("Green"),
        "amber" => tr("Amber"),
        "red" => tr("Red"),
        "pink" => tr("Pink"),
        "purple" => tr("Purple"),
        "teal" => tr("Teal"),
        _ => return color.to_string(),
    };
    label.to_string()
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct Workspace {
    pub id: u32,
    pub name: String,
    pub color: String,
    /// Its own cookies and site data. Set when it is made, never changed.
    pub own_logins: bool,
}

impl Workspace {
    /// The name to show: the first workspace's is stored in English until the
    /// user changes it.
    pub fn display_name(&self) -> &str {
        if self.id == DEFAULT_ID && self.name == "Default" {
            tr("Default")
        } else {
            &self.name
        }
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Workspace {
            id: DEFAULT_ID,
            name: "Default".into(),
            color: COLORS[1].into(),
            own_logins: false,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct Workspaces {
    pub list: Vec<Workspace>,
    /// The next id. Ids are not used again, so neither are data folders.
    pub next_id: u32,
    /// Deleted workspaces whose data folder has not been removed yet.
    pub remove: Vec<u32>,
}

impl Default for Workspaces {
    fn default() -> Self {
        Workspaces {
            list: vec![Workspace::default()],
            next_id: DEFAULT_ID + 1,
            remove: Vec::new(),
        }
    }
}

/// A trimmed name of 1-40 characters without control characters.
pub fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    let length = name.chars().count();
    if length == 0 || length > MAX_NAME {
        bail!(tf(
            "a name has 1 to {max} characters",
            &[("max", &MAX_NAME)]
        ));
    }
    if name.chars().any(char::is_control) {
        bail!(tr("a name cannot have control characters"));
    }
    Ok(name.to_string())
}

pub fn valid_color(color: &str) -> Result<String> {
    if !COLORS.contains(&color) {
        bail!("unknown colour");
    }
    Ok(color.to_string())
}

/// The data folder of a workspace with its own logins, directly below the
/// CEF cache root.
pub fn data_dir(cef_root: &Path, id: u32) -> PathBuf {
    cef_root.join(format!("ws-{id}"))
}

impl Workspaces {
    /// The saved list; the default one alone if there is none or the file is
    /// damaged. A damaged file is kept aside, not written over.
    pub fn load(path: &Path) -> Workspaces {
        let Ok(bytes) = std::fs::read(path) else {
            return Workspaces::default();
        };
        match serde_json::from_slice::<Workspaces>(&bytes) {
            Ok(w) => w.repaired(),
            Err(_) => {
                let _ = std::fs::rename(path, path.with_extension("json.bad"));
                Workspaces::default()
            }
        }
    }

    fn repaired(mut self) -> Workspaces {
        let mut seen = std::collections::HashSet::new();
        self.list.retain(|w| w.id != 0 && seen.insert(w.id));
        for w in &mut self.list {
            w.name = clean_name(&w.name).unwrap_or_else(|_| "Workspace".into());
            if valid_color(&w.color).is_err() {
                w.color = COLORS[0].into();
            }
            if w.id == DEFAULT_ID {
                w.own_logins = false;
            }
        }
        if !seen.contains(&DEFAULT_ID) {
            self.list.insert(0, Workspace::default());
        }
        let highest = self.list.iter().map(|w| w.id).chain(self.remove.clone());
        self.next_id = self.next_id.max(highest.max().unwrap_or(0) + 1);
        self
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn get(&self, id: u32) -> Option<&Workspace> {
        self.list.iter().find(|w| w.id == id)
    }

    pub fn add(&mut self, name: &str, color: &str, own_logins: bool) -> Result<u32> {
        if self.list.len() >= MAX_WORKSPACES {
            bail!(tr("there are too many workspaces"));
        }
        let workspace = Workspace {
            id: self.next_id.max(DEFAULT_ID + 1),
            name: clean_name(name)?,
            color: valid_color(color)?,
            own_logins,
        };
        let id = workspace.id;
        self.next_id = id + 1;
        self.list.push(workspace);
        Ok(id)
    }

    pub fn update(&mut self, id: u32, name: &str, color: &str) -> Result<()> {
        let (name, color) = (clean_name(name)?, valid_color(color)?);
        let w = self
            .list
            .iter_mut()
            .find(|w| w.id == id)
            .context("no such workspace")?;
        w.name = name;
        w.color = color;
        Ok(())
    }

    /// Remove a workspace; its data folder is to be removed at the next start.
    pub fn delete(&mut self, id: u32) -> Result<Workspace> {
        if id == DEFAULT_ID {
            bail!(tr("the default workspace cannot be deleted"));
        }
        let at = self
            .list
            .iter()
            .position(|w| w.id == id)
            .context("no such workspace")?;
        let gone = self.list.remove(at);
        if gone.own_logins {
            self.remove.push(id);
        }
        Ok(gone)
    }

    /// Remove the data folders of deleted workspaces. Only before the browser
    /// engine has opened the profile. Returns true if the list changed.
    pub fn remove_data(&mut self, cef_root: &Path) -> bool {
        let before = self.remove.len();
        let live: Vec<u32> = self.list.iter().map(|w| w.id).collect();
        self.remove.retain(|&id| {
            if id == DEFAULT_ID || live.contains(&id) {
                return false;
            }
            let dir = data_dir(cef_root, id);
            match std::fs::symlink_metadata(&dir) {
                // Only a real folder; a link is left alone.
                Ok(m) if m.is_dir() => std::fs::remove_dir_all(&dir).is_err(),
                _ => false,
            }
        });
        before != self.remove.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_colors() {
        assert_eq!(clean_name("  Work ").unwrap(), "Work");
        assert_eq!(clean_name(&"å".repeat(40)).unwrap().chars().count(), 40);
        for bad in ["", "   ", "a\nb", &"a".repeat(41)] {
            assert!(clean_name(bad).is_err(), "{bad:?}");
        }
        assert!(valid_color("teal").is_ok());
        assert!(valid_color("url(x)").is_err());
    }

    #[test]
    fn add_update_delete() {
        let mut w = Workspaces::default();
        assert_eq!(w.list.len(), 1);
        let a = w.add("Work", "red", true).unwrap();
        let b = w.add("School", "green", false).unwrap();
        assert_eq!((a, b), (2, 3));
        w.update(a, "Job", "blue").unwrap();
        assert!(w.get(a).unwrap().own_logins);
        assert!(w.delete(DEFAULT_ID).is_err());
        w.delete(a).unwrap();
        w.delete(b).unwrap();
        assert_eq!(w.remove, vec![a], "only own logins have a folder");
        assert_eq!(w.add("New", "red", false).unwrap(), 4, "ids are not reused");
    }

    #[test]
    fn saved_and_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspaces.json");
        assert_eq!(Workspaces::load(&path), Workspaces::default());
        let mut w = Workspaces::default();
        w.add("Work", "red", true).unwrap();
        w.save(&path).unwrap();
        assert_eq!(Workspaces::load(&path), w);
        std::fs::write(
            &path,
            r#"{"list":[{"id":7,"name":"","color":"x","own_logins":true}]}"#,
        )
        .unwrap();
        let w = Workspaces::load(&path);
        assert_eq!(w.list[0].id, DEFAULT_ID);
        assert_eq!(w.get(7).unwrap().name, "Workspace");
        assert_eq!(w.next_id, 8);
        std::fs::write(&path, "nonsense").unwrap();
        assert_eq!(Workspaces::load(&path), Workspaces::default());
        assert!(dir.path().join("workspaces.json.bad").exists());
    }

    #[test]
    fn only_deleted_folders_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut w = Workspaces::default();
        let a = w.add("A", "red", true).unwrap();
        let b = w.add("B", "red", true).unwrap();
        for id in [a, b] {
            std::fs::create_dir_all(data_dir(root, id).join("x")).unwrap();
        }
        std::fs::create_dir_all(root.join("Default")).unwrap();
        w.delete(a).unwrap();
        // A wrong entry for a workspace that is in use is dropped.
        w.remove.push(b);
        w.remove.push(DEFAULT_ID);
        assert!(w.remove_data(root));
        assert!(!data_dir(root, a).exists());
        assert!(data_dir(root, b).exists() && root.join("Default").exists());
        assert!(w.remove.is_empty());
    }
}
