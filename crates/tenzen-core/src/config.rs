//! Repository-local config — reads and writes `<repo>/.tenzen/config` (TOML).
//!
//! Phase 1 only understood the `[user]` table (`name`, `email`). Phase 5
//! adds `[remotes.<name>]` tables so `tz clone`/`tz sync` know who to
//! talk to. Any unknown tables are still tolerated on load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TenzenError;
use crate::io_ctx;

/// Parsed shape of `.tenzen/config`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoConfig {
    /// Resolved value of `user.name`, if present.
    pub user_name: Option<String>,
    /// Resolved value of `user.email`, if present.
    pub user_email: Option<String>,
    /// Configured remotes, keyed by short name (e.g. `"origin"`).
    pub remotes: BTreeMap<String, RemoteEntry>,
}

/// A single `[remotes.<name>]` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteEntry {
    /// URL the remote was added at (e.g. `"file:///path/to/source.git"`).
    pub url: String,
}

#[derive(Deserialize, Serialize, Default)]
struct RawConfig {
    #[serde(default, skip_serializing_if = "RawUser::is_empty")]
    user: RawUser,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    remotes: BTreeMap<String, RawRemote>,
}

#[derive(Deserialize, Serialize, Default)]
struct RawUser {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
}

impl RawUser {
    fn is_empty(&self) -> bool {
        self.name.is_none() && self.email.is_none()
    }
}

#[derive(Deserialize, Serialize, Default)]
struct RawRemote {
    url: String,
}

impl RepoConfig {
    /// Returns the path the config is read from inside a repository.
    pub fn path_in(repo_root: &Path) -> PathBuf {
        repo_root.join(".tenzen").join("config")
    }

    /// Loads the config. Returns [`RepoConfig::default`] if the file is
    /// absent or empty.
    pub fn load(repo_root: &Path) -> Result<Self, TenzenError> {
        let path = Self::path_in(repo_root);
        if !io_ctx::try_exists(&path)? {
            return Ok(Self::default());
        }
        let text = io_ctx::read_to_string(&path)?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let raw: RawConfig = toml::from_str(&text).map_err(|e| TenzenError::InvalidObject {
            context: "config".to_string(),
            reason: e.to_string(),
        })?;
        let remotes = raw
            .remotes
            .into_iter()
            .map(|(k, v)| (k, RemoteEntry { url: v.url }))
            .collect();
        Ok(Self {
            user_name: raw.user.name,
            user_email: raw.user.email,
            remotes,
        })
    }

    /// Writes the config back to `<repo>/.tenzen/config` as TOML. The
    /// `.tenzen/` directory must already exist (typically `Repository::init`
    /// is what creates it).
    pub fn save(&self, repo_root: &Path) -> Result<(), TenzenError> {
        let raw = RawConfig {
            user: RawUser {
                name: self.user_name.clone(),
                email: self.user_email.clone(),
            },
            remotes: self
                .remotes
                .iter()
                .map(|(k, v)| (k.clone(), RawRemote { url: v.url.clone() }))
                .collect(),
        };
        let text = toml::to_string(&raw).map_err(|e| TenzenError::InvalidObject {
            context: "config".to_string(),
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
    fn load_missing_returns_default() {
        let tmp = fresh_repo();
        let cfg = RepoConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg, RepoConfig::default());
    }

    #[test]
    fn load_empty_returns_default() {
        let tmp = fresh_repo();
        std::fs::write(tmp.path().join(".tenzen").join("config"), "").unwrap();
        let cfg = RepoConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg, RepoConfig::default());
    }

    #[test]
    fn load_user_table() {
        let tmp = fresh_repo();
        let body = r#"
            [user]
            name = "Bob"
            email = "bob@example.com"
        "#;
        std::fs::write(tmp.path().join(".tenzen").join("config"), body).unwrap();
        let cfg = RepoConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg.user_name.as_deref(), Some("Bob"));
        assert_eq!(cfg.user_email.as_deref(), Some("bob@example.com"));
    }

    #[test]
    fn load_user_with_only_name() {
        let tmp = fresh_repo();
        let body = "[user]\nname = \"Carol\"\n";
        std::fs::write(tmp.path().join(".tenzen").join("config"), body).unwrap();
        let cfg = RepoConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg.user_name.as_deref(), Some("Carol"));
        assert!(cfg.user_email.is_none());
    }

    #[test]
    fn unknown_sections_are_ignored() {
        let tmp = fresh_repo();
        let body = r#"
            [user]
            name = "X"
            [random]
            key = "value"
        "#;
        std::fs::write(tmp.path().join(".tenzen").join("config"), body).unwrap();
        let cfg = RepoConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg.user_name.as_deref(), Some("X"));
    }

    #[test]
    fn malformed_toml_returns_error() {
        let tmp = fresh_repo();
        std::fs::write(
            tmp.path().join(".tenzen").join("config"),
            "not = valid = toml",
        )
        .unwrap();
        assert!(RepoConfig::load(tmp.path()).is_err());
    }

    #[test]
    fn load_remotes_table() {
        let tmp = fresh_repo();
        let body = r#"
            [remotes.origin]
            url = "file:///path/to/source.git"
            [remotes.upstream]
            url = "file:///path/to/upstream.git"
        "#;
        std::fs::write(tmp.path().join(".tenzen").join("config"), body).unwrap();
        let cfg = RepoConfig::load(tmp.path()).unwrap();
        assert_eq!(cfg.remotes.len(), 2);
        assert_eq!(
            cfg.remotes.get("origin").unwrap().url,
            "file:///path/to/source.git"
        );
        assert_eq!(
            cfg.remotes.get("upstream").unwrap().url,
            "file:///path/to/upstream.git"
        );
    }

    #[test]
    fn save_then_load_round_trips_user_and_remotes() {
        let tmp = fresh_repo();
        let mut remotes = BTreeMap::new();
        remotes.insert(
            "origin".to_string(),
            RemoteEntry {
                url: "file:///x".to_string(),
            },
        );
        let cfg = RepoConfig {
            user_name: Some("Alice".into()),
            user_email: Some("alice@example.com".into()),
            remotes,
        };
        cfg.save(tmp.path()).unwrap();
        let round = RepoConfig::load(tmp.path()).unwrap();
        assert_eq!(round, cfg);
    }

    #[test]
    fn save_with_only_remotes_writes_minimal_toml() {
        let tmp = fresh_repo();
        let mut remotes = BTreeMap::new();
        remotes.insert(
            "origin".to_string(),
            RemoteEntry {
                url: "/local/path".to_string(),
            },
        );
        let cfg = RepoConfig {
            user_name: None,
            user_email: None,
            remotes,
        };
        cfg.save(tmp.path()).unwrap();
        let written = std::fs::read_to_string(tmp.path().join(".tenzen").join("config")).unwrap();
        assert!(written.contains("[remotes.origin]"));
        assert!(!written.contains("[user]"));
    }
}
