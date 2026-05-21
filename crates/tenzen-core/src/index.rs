//! Staging area — the JSON-backed index.
//!
//! Stored at `<repo>/.tenzen/index` as a `serde_json::to_writer_pretty`
//! envelope:
//!
//! ```json
//! { "version": 1, "entries": [{ "path": "...", "oid": "<hex>", ... }] }
//! ```
//!
//! The on-disk format is intentionally diff-friendly for now; later
//! phases can swap in `postcard` without changing the public API.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::io_ctx;
use crate::object::TreeEntryMode;

/// Current on-disk version of the index format.
pub const INDEX_VERSION: u32 = 1;

/// A single staged file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    /// Repository-relative path, always `/`-separated.
    pub path: String,
    /// OID of the blob that holds this file's content.
    #[serde(with = "hex_oid_serde")]
    pub oid: ObjectId,
    /// File-mode classification (file / executable / tree).
    pub mode: TreeEntryMode,
    /// Working-tree file size in bytes (snapshot at stage time).
    pub size: u64,
    /// Working-tree modified-time in nanoseconds since the Unix epoch
    /// (signed to accommodate pre-1970 mtimes).
    #[serde(default)]
    pub mtime_ns: i128,
}

/// Serialised index — a list of [`IndexEntry`] plus a format version.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    /// Format version. Currently always [`INDEX_VERSION`].
    #[serde(default = "default_version")]
    pub version: u32,
    /// Staged entries — sorted by `path` whenever the index is saved.
    #[serde(default)]
    pub entries: Vec<IndexEntry>,
}

fn default_version() -> u32 {
    INDEX_VERSION
}

impl Index {
    /// Returns an empty index at the current version.
    pub fn empty() -> Self {
        Self {
            version: INDEX_VERSION,
            entries: Vec::new(),
        }
    }

    fn path_in(repo_root: &Path) -> PathBuf {
        repo_root.join(".tenzen").join("index")
    }

    /// Loads the index. Returns [`Index::empty`] if the file is missing.
    pub fn load(repo_root: &Path) -> Result<Self, TenzenError> {
        let path = Self::path_in(repo_root);
        if !io_ctx::try_exists(&path)? {
            return Ok(Self::empty());
        }
        let bytes = io_ctx::read(&path)?;
        if bytes.is_empty() {
            return Ok(Self::empty());
        }
        serde_json::from_slice(&bytes).map_err(|e| TenzenError::InvalidObject {
            context: "index".to_string(),
            reason: e.to_string(),
        })
    }

    /// Saves the index, sorting entries by `path` first.
    pub fn save(&self, repo_root: &Path) -> Result<(), TenzenError> {
        let mut to_write = self.clone();
        to_write.entries.sort_by(|a, b| a.path.cmp(&b.path));
        to_write.version = INDEX_VERSION;

        let mut buf =
            serde_json::to_vec_pretty(&to_write).map_err(|e| TenzenError::InvalidObject {
                context: "index".to_string(),
                reason: e.to_string(),
            })?;
        buf.push(b'\n');

        let path = Self::path_in(repo_root);
        if let Some(parent) = path.parent() {
            io_ctx::create_dir_all(parent)?;
        }
        io_ctx::write(&path, &buf)
    }

    /// Adds or replaces an entry by `path`.
    pub fn upsert(&mut self, entry: IndexEntry) {
        if let Some(existing) = self.entries.iter_mut().find(|e| e.path == entry.path) {
            *existing = entry;
        } else {
            self.entries.push(entry);
        }
    }

    /// Removes an entry by exact path. Returns `true` if something was removed.
    pub fn remove(&mut self, path: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.path != path);
        self.entries.len() != before
    }

    /// Looks up an entry by exact path.
    pub fn get(&self, path: &str) -> Option<&IndexEntry> {
        self.entries.iter().find(|e| e.path == path)
    }

    /// Iterates over all entry paths in current order.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.path.as_str())
    }
}

/// Serde adapter that stores [`ObjectId`] as a 64-char lowercase hex string.
mod hex_oid_serde {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::ObjectId;

    pub fn serialize<S>(oid: &ObjectId, ser: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        ser.serialize_str(&oid.to_hex())
    }

    pub fn deserialize<'de, D>(de: D) -> Result<ObjectId, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(de)?;
        ObjectId::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, byte: u8) -> IndexEntry {
        IndexEntry {
            path: path.to_string(),
            oid: ObjectId::from_bytes([byte; 32]),
            mode: TreeEntryMode::File,
            size: 1,
            mtime_ns: 0,
        }
    }

    #[test]
    fn load_returns_empty_when_index_missing() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".tenzen")).unwrap();
        let idx = Index::load(tmp.path()).unwrap();
        assert!(idx.entries.is_empty());
        assert_eq!(idx.version, INDEX_VERSION);
    }

    #[test]
    fn save_then_load_round_trip() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".tenzen")).unwrap();
        let mut idx = Index::empty();
        idx.upsert(entry("zeta", 1));
        idx.upsert(entry("alpha", 2));
        idx.save(tmp.path()).unwrap();
        let loaded = Index::load(tmp.path()).unwrap();
        // Entries are sorted on save.
        assert_eq!(
            loaded
                .entries
                .iter()
                .map(|e| e.path.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "zeta"]
        );
    }

    #[test]
    fn upsert_replaces_existing_path() {
        let mut idx = Index::empty();
        idx.upsert(entry("foo", 1));
        idx.upsert(entry("foo", 9));
        assert_eq!(idx.entries.len(), 1);
        assert_eq!(idx.get("foo").unwrap().oid.as_bytes()[0], 9);
    }

    #[test]
    fn remove_returns_whether_present() {
        let mut idx = Index::empty();
        idx.upsert(entry("a", 1));
        assert!(idx.remove("a"));
        assert!(!idx.remove("a"));
    }

    #[test]
    fn entry_oid_serialises_as_lowercase_hex() {
        let idx = Index {
            version: INDEX_VERSION,
            entries: vec![entry("a", 0xab)],
        };
        let json = serde_json::to_string(&idx).unwrap();
        assert!(
            json.contains(&"ab".repeat(32)),
            "json should contain 64-char hex; got: {json}"
        );
    }
}
