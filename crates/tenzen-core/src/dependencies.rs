//! Versioned dependencies (Phase 7) — the Tenzen replacement for Git
//! submodules.
//!
//! Two related files:
//!
//! * `.tenzen/dependencies.toml` — the **manifest**: a versioned list of
//!   `[deps.<subpath>]` entries declaring upstream URLs and the user's
//!   chosen ref (a branch name or a 64-char commit OID).
//! * `tenzen.lock` (repo root) — the **lockfile**: the same set of
//!   entries plus the resolved commit OID at the time of `tz dependency
//!   add`/`update`/`lock`. The lockfile is deterministic: keys are
//!   sorted, so a re-run from the same state produces a byte-identical
//!   file. Designed to be committed alongside the manifest, like
//!   `Cargo.lock`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::io_ctx;

/// Current on-disk version of both `.tenzen/dependencies.toml` and
/// `tenzen.lock`.
pub const DEPENDENCIES_VERSION: u32 = 1;

/// Parsed shape of `.tenzen/dependencies.toml`.
///
/// Keyed by the local subpath where the dependency lives (e.g.
/// `libs/parser`). `BTreeMap` keeps both the in-memory iteration order
/// and the serialised TOML deterministic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyManifest {
    /// Format version. Always [`DEPENDENCIES_VERSION`] on save.
    #[serde(default = "default_version")]
    pub version: u32,
    /// Declared dependencies, keyed by local subpath.
    #[serde(default)]
    pub deps: BTreeMap<String, DependencyEntry>,
}

/// One declared dependency.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyEntry {
    /// URL of the upstream repository.
    pub url: String,
    /// Ref the user pinned to (a branch name or a 64-char commit OID).
    pub r#ref: String,
}

/// Parsed shape of `tenzen.lock`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyLock {
    /// Format version. Always [`DEPENDENCIES_VERSION`] on save.
    #[serde(default = "default_version")]
    pub version: u32,
    /// Resolved dependencies, keyed by local subpath.
    #[serde(default)]
    pub deps: BTreeMap<String, LockedDependency>,
}

/// One locked dependency entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedDependency {
    /// URL of the upstream repository (mirrors the manifest entry).
    pub url: String,
    /// Ref the user pinned to (mirrors the manifest entry).
    pub r#ref: String,
    /// The commit OID `ref` resolved to at lock time.
    pub resolved_commit: ObjectId,
}

fn default_version() -> u32 {
    DEPENDENCIES_VERSION
}

impl Default for DependencyManifest {
    fn default() -> Self {
        Self {
            version: DEPENDENCIES_VERSION,
            deps: BTreeMap::new(),
        }
    }
}

impl Default for DependencyLock {
    fn default() -> Self {
        Self {
            version: DEPENDENCIES_VERSION,
            deps: BTreeMap::new(),
        }
    }
}

impl DependencyManifest {
    /// Where the manifest is read from inside a repository.
    pub fn path_in(repo_root: &Path) -> PathBuf {
        repo_root.join(".tenzen").join("dependencies.toml")
    }

    /// Loads the manifest. Returns the default (empty) instance if the
    /// file does not exist or is empty.
    pub fn load(repo_root: &Path) -> Result<Self, TenzenError> {
        let path = Self::path_in(repo_root);
        if !io_ctx::try_exists(&path)? {
            return Ok(Self::default());
        }
        let text = io_ctx::read_to_string(&path)?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        toml::from_str(&text).map_err(|e| TenzenError::InvalidObject {
            context: "dependencies.toml".to_string(),
            reason: e.to_string(),
        })
    }

    /// Writes the manifest as TOML. The `.tenzen/` directory must already
    /// exist.
    pub fn save(&self, repo_root: &Path) -> Result<(), TenzenError> {
        let mut to_write = self.clone();
        to_write.version = DEPENDENCIES_VERSION;
        let text = toml::to_string(&to_write).map_err(|e| TenzenError::InvalidObject {
            context: "dependencies.toml".to_string(),
            reason: e.to_string(),
        })?;
        io_ctx::write(&Self::path_in(repo_root), text.as_bytes())
    }
}

impl DependencyLock {
    /// Where the lockfile lives — at the repository root, not under
    /// `.tenzen/`. Designed to be tracked by the user, like `Cargo.lock`.
    pub fn path_in(repo_root: &Path) -> PathBuf {
        repo_root.join("tenzen.lock")
    }

    /// Loads the lockfile. Returns the default (empty) instance if the
    /// file does not exist or is empty.
    pub fn load(repo_root: &Path) -> Result<Self, TenzenError> {
        let path = Self::path_in(repo_root);
        if !io_ctx::try_exists(&path)? {
            return Ok(Self::default());
        }
        let text = io_ctx::read_to_string(&path)?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        toml::from_str(&text).map_err(|e| TenzenError::InvalidObject {
            context: "tenzen.lock".to_string(),
            reason: e.to_string(),
        })
    }

    /// Writes the lockfile as TOML.
    pub fn save(&self, repo_root: &Path) -> Result<(), TenzenError> {
        let mut to_write = self.clone();
        to_write.version = DEPENDENCIES_VERSION;
        let text = toml::to_string(&to_write).map_err(|e| TenzenError::InvalidObject {
            context: "tenzen.lock".to_string(),
            reason: e.to_string(),
        })?;
        io_ctx::write(&Self::path_in(repo_root), text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_repo() -> tempfile::TempDir {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".tenzen")).unwrap();
        tmp
    }

    #[test]
    fn manifest_load_missing_returns_default() {
        let tmp = fresh_repo();
        let m = DependencyManifest::load(tmp.path()).unwrap();
        assert_eq!(m, DependencyManifest::default());
    }

    #[test]
    fn manifest_round_trip() {
        let tmp = fresh_repo();
        let mut m = DependencyManifest::default();
        m.deps.insert(
            "libs/parser".to_string(),
            DependencyEntry {
                url: "file:///remote/parser.git".to_string(),
                r#ref: "v2.1.0".to_string(),
            },
        );
        m.deps.insert(
            "vendor/foo".to_string(),
            DependencyEntry {
                url: "file:///remote/foo.git".to_string(),
                r#ref: "main".to_string(),
            },
        );
        m.save(tmp.path()).unwrap();
        let round = DependencyManifest::load(tmp.path()).unwrap();
        assert_eq!(round, m);
    }

    #[test]
    fn lock_load_missing_returns_default() {
        let tmp = fresh_repo();
        let l = DependencyLock::load(tmp.path()).unwrap();
        assert_eq!(l, DependencyLock::default());
    }

    #[test]
    fn lock_round_trip() {
        let tmp = fresh_repo();
        let mut l = DependencyLock::default();
        l.deps.insert(
            "libs/parser".to_string(),
            LockedDependency {
                url: "file:///remote/parser.git".to_string(),
                r#ref: "v2.1.0".to_string(),
                resolved_commit: ObjectId::hash_bytes(b"commit-a"),
            },
        );
        l.save(tmp.path()).unwrap();
        let round = DependencyLock::load(tmp.path()).unwrap();
        assert_eq!(round, l);
    }

    #[test]
    fn lock_is_deterministic_under_reorder() {
        // Two different insertion orders must produce byte-identical TOML.
        let tmp_a = fresh_repo();
        let mut a = DependencyLock::default();
        a.deps.insert(
            "z".to_string(),
            LockedDependency {
                url: "u-z".into(),
                r#ref: "main".into(),
                resolved_commit: ObjectId::hash_bytes(b"z"),
            },
        );
        a.deps.insert(
            "a".to_string(),
            LockedDependency {
                url: "u-a".into(),
                r#ref: "main".into(),
                resolved_commit: ObjectId::hash_bytes(b"a"),
            },
        );
        a.save(tmp_a.path()).unwrap();

        let tmp_b = fresh_repo();
        let mut b = DependencyLock::default();
        b.deps.insert(
            "a".to_string(),
            LockedDependency {
                url: "u-a".into(),
                r#ref: "main".into(),
                resolved_commit: ObjectId::hash_bytes(b"a"),
            },
        );
        b.deps.insert(
            "z".to_string(),
            LockedDependency {
                url: "u-z".into(),
                r#ref: "main".into(),
                resolved_commit: ObjectId::hash_bytes(b"z"),
            },
        );
        b.save(tmp_b.path()).unwrap();

        let bytes_a = std::fs::read(tmp_a.path().join("tenzen.lock")).unwrap();
        let bytes_b = std::fs::read(tmp_b.path().join("tenzen.lock")).unwrap();
        assert_eq!(bytes_a, bytes_b);
    }

    #[test]
    fn malformed_toml_errors() {
        let tmp = fresh_repo();
        std::fs::write(
            tmp.path().join(".tenzen").join("dependencies.toml"),
            "not = valid = toml",
        )
        .unwrap();
        assert!(DependencyManifest::load(tmp.path()).is_err());
    }
}
