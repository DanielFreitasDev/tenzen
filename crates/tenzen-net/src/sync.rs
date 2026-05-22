//! `tz sync` orchestration — fetch + (optional) fast-forward.

use std::collections::HashSet;

use serde::Serialize;
use tenzen_core::{HeadState, ObjectId, Repository, TenzenError};
use tenzen_oplog::BranchUpdate;

use crate::fetch::{fetch, FetchReport};

/// Outcome of the integration step (the "merge if not fetch-only" stage).
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncOutcome {
    /// `--fetch-only` was passed; integration was skipped.
    FetchOnly,
    /// Local branch was already at the remote tip.
    AlreadyUpToDate,
    /// Local branch was fast-forwarded to match the remote tip.
    FastForwarded(BranchUpdate),
}

/// Combined report covering both phases of `tz sync`.
#[derive(Clone, Debug, Serialize)]
pub struct SyncReport {
    /// Fetch step result.
    pub fetch: FetchReport,
    /// Integration step result.
    pub outcome: SyncOutcome,
}

/// Runs `tz sync` against `remote_name`. When `fetch_only` is false, the
/// current branch is fast-forwarded to the remote-tracking tip if (and
/// only if) the local branch is a strict ancestor of it.
pub fn sync(
    repo: &Repository,
    remote_name: &str,
    fetch_only: bool,
) -> Result<SyncReport, TenzenError> {
    let fetch_report = fetch(repo, remote_name)?;
    if fetch_only {
        return Ok(SyncReport {
            fetch: fetch_report,
            outcome: SyncOutcome::FetchOnly,
        });
    }

    // Identify the current branch. Detached HEAD has no upstream
    // semantics, so we error rather than guess.
    let head = repo.refs().read_head()?;
    let (branch, local_oid) = match head {
        HeadState::Symref { branch, target } => (branch, target),
        HeadState::Detached(_) => {
            return Err(TenzenError::NetworkError {
                reason: "cannot fast-forward in detached HEAD state".to_string(),
            });
        }
    };

    let remote_oid = repo
        .refs()
        .read_remote_branch(remote_name, &branch)?
        .ok_or_else(|| TenzenError::NetworkError {
            reason: format!(
                "remote-tracking ref refs/remotes/{remote_name}/{branch} is missing — \
                 has the remote ever advertised this branch?"
            ),
        })?;

    // Already up-to-date?
    if Some(remote_oid) == local_oid {
        return Ok(SyncReport {
            fetch: fetch_report,
            outcome: SyncOutcome::AlreadyUpToDate,
        });
    }

    // Unborn local branch — accept the remote as the initial state.
    let Some(local_tip) = local_oid else {
        repo.refs().write_branch(&branch, remote_oid)?;
        repo.checkout_initial_tree(remote_oid)?;
        return Ok(SyncReport {
            fetch: fetch_report,
            outcome: SyncOutcome::FastForwarded(BranchUpdate {
                branch,
                from: ObjectId::from_bytes([0u8; 32]),
                to: remote_oid,
            }),
        });
    };

    // Fast-forward iff local_tip is an ancestor of remote_oid.
    if is_ancestor(repo, local_tip, remote_oid)? {
        repo.refs().write_branch(&branch, remote_oid)?;
        repo.checkout_initial_tree(remote_oid)?;
        Ok(SyncReport {
            fetch: fetch_report,
            outcome: SyncOutcome::FastForwarded(BranchUpdate {
                branch,
                from: local_tip,
                to: remote_oid,
            }),
        })
    } else {
        Err(TenzenError::NotFastForward {
            local: local_tip,
            remote: remote_oid,
        })
    }
}

/// Returns true iff `ancestor` is reachable from `descendant` via parent
/// links (i.e. the fast-forward predicate).
fn is_ancestor(
    repo: &Repository,
    ancestor: ObjectId,
    descendant: ObjectId,
) -> Result<bool, TenzenError> {
    if ancestor == descendant {
        return Ok(true);
    }
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut stack = vec![descendant];
    while let Some(oid) = stack.pop() {
        if !seen.insert(oid) {
            continue;
        }
        let parents = match repo.store().read(oid)? {
            tenzen_core::Object::Commit(c) => c.parents,
            other => {
                return Err(TenzenError::InvalidObject {
                    context: "sync ancestor check".to_string(),
                    reason: format!("expected commit at {oid}, got {:?}", other.kind()),
                });
            }
        };
        for p in parents {
            if p == ancestor {
                return Ok(true);
            }
            stack.push(p);
        }
    }
    Ok(false)
}
