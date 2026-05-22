//! `tz sync` orchestration — fetch + (optional) integrate.
//!
//! Integration step has three strategies:
//!   * [`SyncStrategy::FastForward`] — only advance when the local tip
//!     is a strict ancestor of the remote tip. Errors otherwise.
//!   * [`SyncStrategy::Rebase`] — when histories diverge, re-apply
//!     local-only commits on top of the remote tip via three-way
//!     merge. Conflicts surface through the existing conflict-entry
//!     index machinery.
//!   * [`SyncStrategy::Merge`] — when histories diverge, create a
//!     merge commit using [`Repository::merge`].

use std::collections::HashSet;

use serde::Serialize;
use tenzen_core::{HeadState, Identity, MergeKind, Object, ObjectId, Repository, TenzenError};
use tenzen_oplog::BranchUpdate;

use crate::fetch::{fetch, FetchReport};

/// How `tz sync` should integrate divergent histories.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStrategy {
    /// Refuse to integrate unless the local branch is a strict ancestor
    /// of the remote (the legacy behaviour).
    FastForward,
    /// Re-apply local-only commits on top of the remote tip when
    /// histories diverge. This is the spec's default and matches
    /// Jujutsu's behaviour.
    #[default]
    Rebase,
    /// Create a merge commit when histories diverge.
    Merge,
}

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
    /// Local commits were re-applied on top of the remote tip.
    Rebased {
        /// Branch update covering the new local tip.
        update: BranchUpdate,
        /// Number of commits that were re-applied.
        commits_replayed: usize,
    },
    /// A merge commit was created.
    Merged {
        /// Branch update covering the new merge commit.
        update: BranchUpdate,
        /// OID of the new merge commit.
        merge_commit: ObjectId,
    },
    /// Integration left conflicts pending in the index. No ref update
    /// has been recorded; the user must resolve and commit.
    Conflicted {
        /// Branch name that was being integrated into.
        branch: String,
        /// Sorted list of conflicting paths.
        conflicted_paths: Vec<String>,
    },
}

/// Combined report covering both phases of `tz sync`.
#[derive(Clone, Debug, Serialize)]
pub struct SyncReport {
    /// Fetch step result.
    pub fetch: FetchReport,
    /// Strategy that was used for integration.
    pub strategy: SyncStrategy,
    /// Integration step result.
    pub outcome: SyncOutcome,
}

/// Legacy entry point — defaults to fast-forward-only integration so
/// older tests and oplog entries keep their behaviour. New callers
/// should prefer [`sync_with_strategy`].
pub fn sync(
    repo: &Repository,
    remote_name: &str,
    fetch_only: bool,
) -> Result<SyncReport, TenzenError> {
    sync_with_strategy(repo, remote_name, fetch_only, SyncStrategy::FastForward)
}

/// Runs `tz sync` against `remote_name`. Integration follows `strategy`.
pub fn sync_with_strategy(
    repo: &Repository,
    remote_name: &str,
    fetch_only: bool,
    strategy: SyncStrategy,
) -> Result<SyncReport, TenzenError> {
    let fetch_report = fetch(repo, remote_name)?;
    if fetch_only {
        return Ok(SyncReport {
            fetch: fetch_report,
            strategy,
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
                reason: "cannot integrate from detached HEAD".to_string(),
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
            strategy,
            outcome: SyncOutcome::AlreadyUpToDate,
        });
    }

    // Unborn local branch — accept the remote as the initial state.
    let Some(local_tip) = local_oid else {
        repo.refs().write_branch(&branch, remote_oid)?;
        repo.checkout_initial_tree(remote_oid)?;
        return Ok(SyncReport {
            fetch: fetch_report,
            strategy,
            outcome: SyncOutcome::FastForwarded(BranchUpdate {
                branch,
                from: ObjectId::from_bytes([0u8; 32]),
                to: remote_oid,
            }),
        });
    };

    // Fast-forward case applies regardless of strategy when local is
    // strictly behind remote.
    if is_ancestor(repo, local_tip, remote_oid)? {
        repo.refs().write_branch(&branch, remote_oid)?;
        repo.checkout_initial_tree(remote_oid)?;
        return Ok(SyncReport {
            fetch: fetch_report,
            strategy,
            outcome: SyncOutcome::FastForwarded(BranchUpdate {
                branch,
                from: local_tip,
                to: remote_oid,
            }),
        });
    }

    match strategy {
        SyncStrategy::FastForward => Err(TenzenError::NotFastForward {
            local: local_tip,
            remote: remote_oid,
        }),
        SyncStrategy::Merge => integrate_merge(repo, fetch_report, &branch, local_tip, remote_oid),
        SyncStrategy::Rebase => {
            integrate_rebase(repo, fetch_report, &branch, local_tip, remote_oid)
        }
    }
}

/// Integration via `Repository::merge`.
fn integrate_merge(
    repo: &Repository,
    fetch_report: FetchReport,
    branch: &str,
    local_tip: ObjectId,
    remote_oid: ObjectId,
) -> Result<SyncReport, TenzenError> {
    // `Repository::merge` operates by *branch name*, so we route through
    // the remote-tracking ref's local branch view. Easiest path: write a
    // synthetic local ref `__sync_target__` pointing at remote_oid, merge
    // it, then delete it.
    let synth = format!("sync/target/{branch}");
    if repo.refs().branch_exists(&synth)? {
        // Stale leftover from a previous failed run — overwrite.
        repo.refs().write_branch(&synth, remote_oid)?;
    } else {
        repo.refs().write_branch(&synth, remote_oid)?;
    }
    let identity = Identity::resolve(repo.root())?;
    let merge_report = repo.merge(&synth, &identity, false);
    // Always remove the synthetic ref before propagating any error.
    let _ = repo.refs().delete_branch(&synth);
    let report = merge_report?;
    match report.kind {
        MergeKind::AlreadyUpToDate => Ok(SyncReport {
            fetch: fetch_report,
            strategy: SyncStrategy::Merge,
            outcome: SyncOutcome::AlreadyUpToDate,
        }),
        MergeKind::FastForward => Ok(SyncReport {
            fetch: fetch_report,
            strategy: SyncStrategy::Merge,
            outcome: SyncOutcome::FastForwarded(BranchUpdate {
                branch: branch.to_string(),
                from: local_tip,
                to: remote_oid,
            }),
        }),
        MergeKind::ThreeWayClean => {
            let commit_oid = report.commit_oid.expect("clean merge always has a commit");
            Ok(SyncReport {
                fetch: fetch_report,
                strategy: SyncStrategy::Merge,
                outcome: SyncOutcome::Merged {
                    update: BranchUpdate {
                        branch: branch.to_string(),
                        from: local_tip,
                        to: commit_oid,
                    },
                    merge_commit: commit_oid,
                },
            })
        }
        MergeKind::ThreeWayConflicted => Ok(SyncReport {
            fetch: fetch_report,
            strategy: SyncStrategy::Merge,
            outcome: SyncOutcome::Conflicted {
                branch: branch.to_string(),
                conflicted_paths: report.conflicted_paths,
            },
        }),
        MergeKind::Unrelated => Err(TenzenError::MergeUnrelated { tip: remote_oid }),
    }
}

/// Integration via a simple rebase: walk local-only commits from oldest
/// to newest, replaying each on top of the remote tip via three-way
/// merge against the previous parent's tree. Conflicts halt the rebase
/// and surface through the index.
fn integrate_rebase(
    repo: &Repository,
    fetch_report: FetchReport,
    branch: &str,
    local_tip: ObjectId,
    remote_oid: ObjectId,
) -> Result<SyncReport, TenzenError> {
    let merge_base = repo
        .merge_base(local_tip, remote_oid)?
        .ok_or(TenzenError::MergeUnrelated { tip: remote_oid })?;

    // Walk local-only commits from merge base (exclusive) to local_tip
    // (inclusive), oldest first.
    let to_replay = local_commits_between(repo, merge_base, local_tip)?;
    if to_replay.is_empty() {
        // Nothing to replay; the remote already includes everything we
        // have. Just fast-forward.
        repo.refs().write_branch(branch, remote_oid)?;
        repo.checkout_initial_tree(remote_oid)?;
        return Ok(SyncReport {
            fetch: fetch_report,
            strategy: SyncStrategy::Rebase,
            outcome: SyncOutcome::FastForwarded(BranchUpdate {
                branch: branch.to_string(),
                from: local_tip,
                to: remote_oid,
            }),
        });
    }

    let identity = Identity::resolve(repo.root())?;
    let replay = repo.replay_commits_on(remote_oid, &to_replay, &identity, branch)?;
    if !replay.conflicted_paths.is_empty() {
        return Ok(SyncReport {
            fetch: fetch_report,
            strategy: SyncStrategy::Rebase,
            outcome: SyncOutcome::Conflicted {
                branch: branch.to_string(),
                conflicted_paths: replay.conflicted_paths,
            },
        });
    }

    let new_tip = replay.new_tip;
    repo.refs().write_branch(branch, new_tip)?;
    repo.checkout_initial_tree(new_tip)?;
    Ok(SyncReport {
        fetch: fetch_report,
        strategy: SyncStrategy::Rebase,
        outcome: SyncOutcome::Rebased {
            update: BranchUpdate {
                branch: branch.to_string(),
                from: local_tip,
                to: new_tip,
            },
            commits_replayed: to_replay.len(),
        },
    })
}

fn local_commits_between(
    repo: &Repository,
    base: ObjectId,
    tip: ObjectId,
) -> Result<Vec<ObjectId>, TenzenError> {
    let mut order = Vec::new();
    let mut stack = vec![(tip, false)];
    let mut visited: HashSet<ObjectId> = HashSet::new();
    while let Some((oid, expanded)) = stack.pop() {
        if oid == base {
            continue;
        }
        if expanded {
            if visited.insert(oid) {
                order.push(oid);
            }
            continue;
        }
        if visited.contains(&oid) {
            continue;
        }
        stack.push((oid, true));
        let parents = match repo.store().read(oid)? {
            Object::Commit(c) => c.parents,
            other => {
                return Err(TenzenError::InvalidObject {
                    context: "rebase walk".to_string(),
                    reason: format!("expected commit at {oid}, got {:?}", other.kind()),
                });
            }
        };
        for p in parents {
            if p != base && !visited.contains(&p) {
                stack.push((p, false));
            }
        }
    }
    Ok(order)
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
