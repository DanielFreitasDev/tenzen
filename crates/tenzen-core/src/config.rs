//! Repository-local config — reads and writes `<repo>/.tenzen/config` (TOML).
//!
//! Phase 1 only understood the `[user]` table (`name`, `email`). Phase 5
//! adds `[remotes.<name>]` tables so `tz clone`/`tz sync` know who to
//! talk to. Phase 7 adds the `[signing]` table that toggles commit
//! signing and points at the SSH private key. Any unknown tables are
//! still tolerated on load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TenzenError;
use crate::io_ctx;

/// Parsed shape of `.tenzen/config`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoConfig {
    /// Resolved value of `user.name`, if present.
    pub user_name: Option<String>,
    /// Resolved value of `user.email`, if present.
    pub user_email: Option<String>,
    /// Configured remotes, keyed by short name (e.g. `"origin"`).
    pub remotes: BTreeMap<String, RemoteEntry>,
    /// Commit-signing configuration (Phase 7).
    pub signing: SigningConfig,
}

/// A single `[remotes.<name>]` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntry {
    /// URL the remote was added at (e.g. `"file:///path/to/source.git"`).
    pub url: String,
}

/// Which signing backend the user has selected.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SigningBackend {
    /// SSH/Ed25519 (in-process via `ssh-key`). Default.
    #[default]
    Ssh,
    /// GPG via the system `gpg` binary.
    Gpg,
    /// Sigstore via `gitsign` (preferred) or `cosign sign-blob`.
    Sigstore,
}

impl SigningBackend {
    /// Round-trips a `--backend` argument value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Gpg => "gpg",
            Self::Sigstore => "sigstore",
        }
    }
}

/// Parsed `[signing]` table.
///
/// `enabled` is the master switch (`tz config signing on/off`).
/// `backend` chooses between SSH, GPG, and Sigstore. The remaining
/// fields are backend-specific:
///
/// - `key_path` (SSH): optional override for the private key location;
///   when absent, signing falls back to `$HOME/.ssh/id_ed25519`.
/// - `key_id` (GPG): optional `--local-user` argument to `gpg`.
/// - `identity` (Sigstore): optional OIDC identity / `--identity-token`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningConfig {
    /// Whether new commits should be signed.
    pub enabled: bool,
    /// Which signing backend to use.
    pub backend: SigningBackend,
    /// Optional SSH private-key path (supports a leading `~/` against `$HOME`).
    pub key_path: Option<String>,
    /// Optional GPG key ID (`--local-user`).
    pub key_id: Option<String>,
    /// Optional Sigstore identity token.
    pub identity: Option<String>,
}

#[derive(Deserialize, Serialize, Default)]
struct RawConfig {
    #[serde(default, skip_serializing_if = "RawUser::is_empty")]
    user: RawUser,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    remotes: BTreeMap<String, RawRemote>,
    #[serde(default, skip_serializing_if = "RawSigning::is_empty")]
    signing: RawSigning,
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

#[derive(Deserialize, Serialize, Default)]
struct RawSigning {
    #[serde(default, skip_serializing_if = "is_false")]
    enabled: bool,
    #[serde(default, skip_serializing_if = "is_default_backend")]
    backend: SigningBackend,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<String>,
}

impl RawSigning {
    fn is_empty(&self) -> bool {
        !self.enabled
            && matches!(self.backend, SigningBackend::Ssh)
            && self.key_path.is_none()
            && self.key_id.is_none()
            && self.identity.is_none()
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_default_backend(b: &SigningBackend) -> bool {
    matches!(b, SigningBackend::Ssh)
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(b: &bool) -> bool {
    !*b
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
            signing: SigningConfig {
                enabled: raw.signing.enabled,
                backend: raw.signing.backend,
                key_path: raw.signing.key_path,
                key_id: raw.signing.key_id,
                identity: raw.signing.identity,
            },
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
            signing: RawSigning {
                enabled: self.signing.enabled,
                backend: self.signing.backend,
                key_path: self.signing.key_path.clone(),
                key_id: self.signing.key_id.clone(),
                identity: self.signing.identity.clone(),
            },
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
            signing: SigningConfig::default(),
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
            signing: SigningConfig::default(),
        };
        cfg.save(tmp.path()).unwrap();
        let written = std::fs::read_to_string(tmp.path().join(".tenzen").join("config")).unwrap();
        assert!(written.contains("[remotes.origin]"));
        assert!(!written.contains("[user]"));
        assert!(!written.contains("[signing]"));
    }

    #[test]
    fn signing_backend_roundtrips_in_config() {
        let tmp = fresh_repo();
        let cfg = RepoConfig {
            signing: SigningConfig {
                enabled: true,
                backend: SigningBackend::Gpg,
                key_id: Some("ABCDEF1234".into()),
                ..SigningConfig::default()
            },
            ..RepoConfig::default()
        };
        cfg.save(tmp.path()).unwrap();
        let written = std::fs::read_to_string(tmp.path().join(".tenzen").join("config")).unwrap();
        assert!(written.contains("backend = \"gpg\""));
        assert!(written.contains("key_id = \"ABCDEF1234\""));
        let round = RepoConfig::load(tmp.path()).unwrap();
        assert_eq!(round, cfg);
    }

    #[test]
    fn load_signing_table() {
        let tmp = fresh_repo();
        let body = r#"
            [signing]
            enabled = true
            key_path = "~/.ssh/id_ed25519_tz"
        "#;
        std::fs::write(tmp.path().join(".tenzen").join("config"), body).unwrap();
        let cfg = RepoConfig::load(tmp.path()).unwrap();
        assert!(cfg.signing.enabled);
        assert_eq!(
            cfg.signing.key_path.as_deref(),
            Some("~/.ssh/id_ed25519_tz")
        );
    }

    #[test]
    fn save_then_load_round_trips_signing() {
        let tmp = fresh_repo();
        let cfg = RepoConfig {
            user_name: None,
            user_email: None,
            remotes: BTreeMap::new(),
            signing: SigningConfig {
                enabled: true,
                backend: SigningBackend::Ssh,
                key_path: Some("/custom/key".into()),
                key_id: None,
                identity: None,
            },
        };
        cfg.save(tmp.path()).unwrap();
        let round = RepoConfig::load(tmp.path()).unwrap();
        assert_eq!(round, cfg);
    }

    #[test]
    fn empty_signing_is_skipped_on_save() {
        let tmp = fresh_repo();
        let cfg = RepoConfig {
            user_name: Some("A".into()),
            ..RepoConfig::default()
        };
        cfg.save(tmp.path()).unwrap();
        let written = std::fs::read_to_string(tmp.path().join(".tenzen").join("config")).unwrap();
        assert!(!written.contains("[signing]"));
    }
}
