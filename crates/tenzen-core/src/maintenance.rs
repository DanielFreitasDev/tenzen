//! Opportunistic background maintenance — Git-style auto-gc.
//!
//! The CLI dispatch hook (`tenzen-cli/src/main.rs`) calls
//! [`maybe_auto_run`] after every mutating subcommand. The function
//! reads `.tenzen/maintenance/state.json`, decides whether the repo
//! has crossed a threshold (24h since last run OR ≥ 100 operations
//! recorded), and if so launches `maintenance_prune` on a background
//! thread under a lock file so concurrent invocations don't trample
//! each other.
//!
//! All decisions are best-effort — any I/O error degrades gracefully
//! to "skip this auto-run", never propagated back to the user. The
//! manual `tz maintenance run` command remains authoritative.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::TenzenError;
use crate::repo::Repository;

/// Threshold for the time-based trigger.
const AUTO_RUN_AGE: Duration = Duration::from_secs(24 * 3_600);
/// Threshold for the operation-counter trigger.
const AUTO_RUN_OPS: u64 = 100;

/// Persisted state of the auto-gc bookkeeping.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MaintenanceState {
    /// Unix seconds at which the last auto-gc completed. `0` means
    /// "never run".
    #[serde(default)]
    pub last_run_at: u64,
    /// Number of mutations recorded since the last successful run.
    #[serde(default)]
    pub ops_since_last: u64,
}

impl MaintenanceState {
    fn path_in(repo_root: &Path) -> PathBuf {
        repo_root
            .join(".tenzen")
            .join("maintenance")
            .join("state.json")
    }

    fn lock_path(repo_root: &Path) -> PathBuf {
        repo_root
            .join(".tenzen")
            .join("maintenance")
            .join("state.lock")
    }

    /// Loads the state, returning the default if the file is missing.
    pub fn load(repo_root: &Path) -> Result<Self, TenzenError> {
        let path = Self::path_in(repo_root);
        if !path.exists() {
            return Ok(Self::default());
        }
        let bytes = std::fs::read(&path).map_err(|source| TenzenError::IoAt {
            path: path.clone(),
            source,
        })?;
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let state: Self =
            serde_json::from_slice(&bytes).map_err(|e| TenzenError::InvalidObject {
                context: "maintenance/state.json".to_string(),
                reason: e.to_string(),
            })?;
        Ok(state)
    }

    /// Writes the state atomically.
    pub fn save(&self, repo_root: &Path) -> Result<(), TenzenError> {
        let path = Self::path_in(repo_root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| TenzenError::IoAt {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| TenzenError::InvalidObject {
            context: "maintenance/state.json".to_string(),
            reason: e.to_string(),
        })?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes).map_err(|source| TenzenError::IoAt {
            path: tmp.clone(),
            source,
        })?;
        std::fs::rename(&tmp, &path).map_err(|source| TenzenError::IoAt {
            path: path.clone(),
            source,
        })
    }
}

/// Reason an auto-gc cycle was triggered (for diagnostics).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AutoRunReason {
    /// `last_run_at` is older than [`AUTO_RUN_AGE`].
    AgeThreshold,
    /// `ops_since_last` ≥ [`AUTO_RUN_OPS`].
    OpsThreshold,
}

/// Decides whether the repo's auto-gc state warrants running
/// `maintenance_prune`. When yes, increments the ops counter,
/// acquires a lock file, runs `maintenance_prune` *synchronously on a
/// background thread* (so the foreground command returns immediately),
/// and resets the state on success.
///
/// Always returns `Ok(())` — any failure logs nothing (we don't have
/// a logger here) and silently does nothing, preserving the
/// "best-effort" contract.
pub fn maybe_auto_run(repo: &Repository) {
    // Increment the ops counter first so we always reflect that
    // *something* happened, even if the threshold check or the spawn
    // fails downstream.
    let Ok(mut state) = MaintenanceState::load(repo.root()) else {
        return;
    };
    state.ops_since_last = state.ops_since_last.saturating_add(1);

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let trigger = decide_trigger(&state, now);
    if trigger.is_none() {
        let _ = state.save(repo.root());
        return;
    }

    // Take the lock; if another process holds it, just persist the
    // incremented counter and bail.
    let lock_path = MaintenanceState::lock_path(repo.root());
    let Some(lock) = acquire_lock(&lock_path) else {
        let _ = state.save(repo.root());
        return;
    };

    // Spawn the actual prune on a worker so the foreground command
    // doesn't block. The thread takes ownership of the repository root
    // and re-opens; we don't move &Repository across thread boundaries.
    let repo_root = repo.root().to_path_buf();
    std::thread::spawn(move || {
        run_in_background(&repo_root, lock);
    });

    // Reset the ops counter optimistically — the worker will commit
    // the timestamp once it's done.
    state.ops_since_last = 0;
    let _ = state.save(repo.root());
}

fn decide_trigger(state: &MaintenanceState, now_secs: u64) -> Option<AutoRunReason> {
    if state.ops_since_last >= AUTO_RUN_OPS {
        return Some(AutoRunReason::OpsThreshold);
    }
    if state.last_run_at == 0 {
        // First run — defer until the ops threshold is reached so
        // brand-new repos aren't gc'd unnecessarily.
        return None;
    }
    let age = now_secs.saturating_sub(state.last_run_at);
    if age >= AUTO_RUN_AGE.as_secs() {
        return Some(AutoRunReason::AgeThreshold);
    }
    None
}

fn acquire_lock(path: &Path) -> Option<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .ok()
}

fn run_in_background(repo_root: &Path, _lock: File) {
    // Best-effort prune. Errors are swallowed because we have no
    // channel to report them on (and the user didn't ask for this run).
    let Ok(repo) = Repository::open(repo_root) else {
        let _ = std::fs::remove_file(MaintenanceState::lock_path(repo_root));
        return;
    };
    let _ = repo.maintenance_prune();
    // Stamp the success timestamp + clear the lock.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut state) = MaintenanceState::load(repo_root) {
        state.last_run_at = now;
        state.ops_since_last = 0;
        let _ = state.save(repo_root);
    }
    let _ = std::fs::remove_file(MaintenanceState::lock_path(repo_root));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decide_trigger_returns_none_for_brand_new_repo() {
        let s = MaintenanceState::default();
        assert!(decide_trigger(&s, 1_000_000).is_none());
    }

    #[test]
    fn decide_trigger_fires_on_ops_threshold() {
        let s = MaintenanceState {
            last_run_at: 0,
            ops_since_last: AUTO_RUN_OPS,
        };
        assert_eq!(decide_trigger(&s, 0), Some(AutoRunReason::OpsThreshold));
    }

    #[test]
    fn decide_trigger_fires_on_age_threshold() {
        let s = MaintenanceState {
            last_run_at: 1,
            ops_since_last: 0,
        };
        let now = 1 + AUTO_RUN_AGE.as_secs();
        assert_eq!(decide_trigger(&s, now), Some(AutoRunReason::AgeThreshold));
    }

    #[test]
    fn state_round_trip_through_disk() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".tenzen")).unwrap();
        let s = MaintenanceState {
            last_run_at: 42,
            ops_since_last: 7,
        };
        s.save(tmp.path()).unwrap();
        let loaded = MaintenanceState::load(tmp.path()).unwrap();
        assert_eq!(loaded.last_run_at, 42);
        assert_eq!(loaded.ops_since_last, 7);
    }
}
