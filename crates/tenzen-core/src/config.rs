//! Repository-local config — reads `<repo>/.tenzen/config` (TOML).
//!
//! Phase 1 understands only the `[user]` table (`name`, `email`). Writes
//! are out of scope until `tz config` lands in Phase 7. Any other tables
//! present in the file are ignored, not rejected, so a config that an
//! older Tenzen wrote still loads in newer Tenzens.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::TenzenError;
use crate::io_ctx;

/// Parsed shape of `.tenzen/config`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoConfig {
    /// Resolved value of `user.name`, if present.
    pub user_name: Option<String>,
    /// Resolved value of `user.email`, if present.
    pub user_email: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawConfig {
    #[serde(default)]
    user: RawUser,
}

#[derive(Deserialize, Default)]
struct RawUser {
    name: Option<String>,
    email: Option<String>,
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
        Ok(Self {
            user_name: raw.user.name,
            user_email: raw.user.email,
        })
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
}
