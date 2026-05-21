//! Author / committer identity for commits.
//!
//! Resolution policy (per field):
//!
//! 1. `TENZEN_AUTHOR_NAME` / `TENZEN_AUTHOR_EMAIL` env vars,
//! 2. `[user] name` / `[user] email` in `.tenzen/config`,
//! 3. Error [`TenzenError::MissingIdentity`].
//!
//! Each field is resolved independently — you can set the name via env
//! and the email via config, or vice versa.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::RepoConfig;
use crate::error::TenzenError;
use crate::object::CommitAuthor;

/// Canonical name of the env var that supplies the author's name.
pub const ENV_AUTHOR_NAME: &str = "TENZEN_AUTHOR_NAME";
/// Canonical name of the env var that supplies the author's email.
pub const ENV_AUTHOR_EMAIL: &str = "TENZEN_AUTHOR_EMAIL";

/// Resolved commit identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// Display name.
    pub name: String,
    /// Email address (no surrounding angle brackets).
    pub email: String,
    /// Wall-clock time at which this identity was resolved. Stamped into
    /// the commit's author/committer block.
    pub when: SystemTime,
}

impl Identity {
    /// Resolves the identity from env then `.tenzen/config`, stamping
    /// the current wall-clock time.
    pub fn resolve(repo_root: &Path) -> Result<Self, TenzenError> {
        let cfg = RepoConfig::load(repo_root)?;
        Self::resolve_with(repo_root, &cfg, &EnvLookup::Real, SystemTime::now())
    }

    /// Like [`Self::resolve`], but folds `MissingIdentity` into `Ok(None)`.
    ///
    /// Useful for operations (like staging) that don't strictly require an
    /// identity but want to attach one to the oplog entry when available.
    pub fn resolve_optional(repo_root: &Path) -> Result<Option<Self>, TenzenError> {
        match Self::resolve(repo_root) {
            Ok(id) => Ok(Some(id)),
            Err(TenzenError::MissingIdentity { .. }) => Ok(None),
            Err(other) => Err(other),
        }
    }

    /// Constructs an identity with an explicit timestamp — handy in tests
    /// that need deterministic commit OIDs.
    pub fn with_time(name: String, email: String, unix_seconds: i64) -> Self {
        let when = unix_to_system_time(unix_seconds);
        Self { name, email, when }
    }

    /// Returns the commit-author block this identity translates to. The
    /// timezone offset is fixed to `+0000` in Phase 1.
    pub fn to_commit_author(&self) -> CommitAuthor {
        CommitAuthor {
            name: self.name.clone(),
            email: self.email.clone(),
            unix_seconds: system_time_to_unix(self.when),
            tz_offset_minutes: 0,
        }
    }

    /// Test-friendly resolver — accepts an `EnvLookup` so tests can pretend
    /// the relevant env vars are set or unset without mutating the real
    /// process environment.
    pub(crate) fn resolve_with(
        _repo_root: &Path,
        cfg: &RepoConfig,
        env: &EnvLookup,
        when: SystemTime,
    ) -> Result<Self, TenzenError> {
        let name = env
            .get(ENV_AUTHOR_NAME)
            .or_else(|| cfg.user_name.clone())
            .ok_or(TenzenError::MissingIdentity {
                var: ENV_AUTHOR_NAME,
            })?;
        let email = env
            .get(ENV_AUTHOR_EMAIL)
            .or_else(|| cfg.user_email.clone())
            .ok_or(TenzenError::MissingIdentity {
                var: ENV_AUTHOR_EMAIL,
            })?;
        Ok(Self { name, email, when })
    }
}

/// Indirection over `std::env::var` so tests can stub the environment
/// without race-prone mutations of the real process env.
pub(crate) enum EnvLookup {
    /// Reads from the real process environment.
    Real,
    /// In-memory map. Missing keys behave like an unset env var.
    #[cfg(test)]
    Stub(std::collections::HashMap<String, String>),
}

impl EnvLookup {
    fn get(&self, key: &str) -> Option<String> {
        match self {
            Self::Real => std::env::var(key).ok().filter(|v| !v.is_empty()),
            #[cfg(test)]
            Self::Stub(map) => map.get(key).cloned(),
        }
    }
}

fn unix_to_system_time(secs: i64) -> SystemTime {
    if secs >= 0 {
        UNIX_EPOCH + std::time::Duration::from_secs(u64::try_from(secs).unwrap_or(0))
    } else {
        UNIX_EPOCH - std::time::Duration::from_secs(u64::try_from(-secs).unwrap_or(0))
    }
}

fn system_time_to_unix(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
        Err(e) => {
            let secs = e.duration().as_secs();
            -i64::try_from(secs).unwrap_or(i64::MAX)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn stub(pairs: &[(&str, &str)]) -> EnvLookup {
        let mut map = HashMap::new();
        for (k, v) in pairs {
            map.insert((*k).to_string(), (*v).to_string());
        }
        EnvLookup::Stub(map)
    }

    #[test]
    fn env_wins_over_config() {
        let cfg = RepoConfig {
            user_name: Some("config-name".into()),
            user_email: Some("config@x".into()),
            ..RepoConfig::default()
        };
        let env = stub(&[(ENV_AUTHOR_NAME, "env-name"), (ENV_AUTHOR_EMAIL, "env@x")]);
        let id =
            Identity::resolve_with(Path::new("."), &cfg, &env, SystemTime::UNIX_EPOCH).unwrap();
        assert_eq!(id.name, "env-name");
        assert_eq!(id.email, "env@x");
    }

    #[test]
    fn config_fills_missing_env_field() {
        let cfg = RepoConfig {
            user_name: Some("config-name".into()),
            user_email: Some("config@x".into()),
            ..RepoConfig::default()
        };
        let env = stub(&[(ENV_AUTHOR_NAME, "env-name")]);
        let id =
            Identity::resolve_with(Path::new("."), &cfg, &env, SystemTime::UNIX_EPOCH).unwrap();
        assert_eq!(id.name, "env-name");
        assert_eq!(id.email, "config@x");
    }

    #[test]
    fn missing_name_errors_with_correct_var() {
        let cfg = RepoConfig {
            user_name: None,
            user_email: Some("e@x".into()),
            ..RepoConfig::default()
        };
        let env = stub(&[]);
        let err =
            Identity::resolve_with(Path::new("."), &cfg, &env, SystemTime::UNIX_EPOCH).unwrap_err();
        match err {
            TenzenError::MissingIdentity { var } => assert_eq!(var, ENV_AUTHOR_NAME),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn missing_email_errors_with_correct_var() {
        let cfg = RepoConfig {
            user_name: Some("n".into()),
            user_email: None,
            ..RepoConfig::default()
        };
        let env = stub(&[]);
        let err =
            Identity::resolve_with(Path::new("."), &cfg, &env, SystemTime::UNIX_EPOCH).unwrap_err();
        match err {
            TenzenError::MissingIdentity { var } => assert_eq!(var, ENV_AUTHOR_EMAIL),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn with_time_produces_stable_commit_author() {
        let id = Identity::with_time("A".into(), "a@x".into(), 1_700_000_000);
        let author = id.to_commit_author();
        assert_eq!(author.unix_seconds, 1_700_000_000);
        assert_eq!(author.tz_offset_minutes, 0);
    }
}
