//! Rebase engine — replay a series of commits onto a new base.
//!
//! Used by:
//!   * `tz sync --rebase` (via `tenzen-net::sync`) — re-apply local-only
//!     commits on top of the upstream tip when histories diverge.
//!   * `tz history rewrite` — re-apply a user-edited plan of commits
//!     onto the same or a different base, supporting `pick`, `reword`,
//!     `drop`, and `squash`.
//!
//! Each step performs a three-way merge with:
//!   * `base` = first parent of the original commit (the parent the
//!     commit was authored against)
//!   * `ours` = the running tip we're building (the new history)
//!   * `theirs` = the commit being replayed
//!
//! Conflicts halt the replay and the report carries the conflicting
//! paths; the caller decides whether to expose them via the index (sync
//! does) or surface them to the user differently (history rewrite does).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::identity::Identity;
use crate::index::ConflictEntry;
use crate::object::{Object, TreeEntryMode};
use crate::repo::Repository;

/// Per-step instruction in a replay plan.
///
/// History rewrite (`tz history rewrite`) translates the user-edited
/// `pick`/`reword`/`drop`/`squash` plan into a `Vec<ReplayStep>`. Sync
/// rebase just emits `Pick` for every local-only commit.
#[derive(Clone, Debug)]
pub enum ReplayStep {
    /// Reapply the commit unchanged.
    Pick {
        /// OID of the commit being replayed.
        commit_oid: ObjectId,
    },
    /// Reapply the commit with a new message.
    Reword {
        /// OID of the commit being replayed.
        commit_oid: ObjectId,
        /// Replacement commit message.
        new_message: String,
    },
    /// Skip this commit entirely.
    Drop {
        /// OID of the commit that was dropped.
        commit_oid: ObjectId,
    },
    /// Reapply on top of the previous step's result but fold its
    /// message and changes into the previous commit (no new commit
    /// produced for this step alone — it merges into the prior pick).
    Squash {
        /// OID of the commit being folded in.
        commit_oid: ObjectId,
    },
}

impl ReplayStep {
    /// OID of the commit this step targets.
    pub fn commit_oid(&self) -> ObjectId {
        match self {
            Self::Pick { commit_oid }
            | Self::Reword { commit_oid, .. }
            | Self::Drop { commit_oid }
            | Self::Squash { commit_oid } => *commit_oid,
        }
    }

    fn skip(&self) -> bool {
        matches!(self, Self::Drop { .. })
    }
}

/// One rewrite produced by [`Repository::replay_commits_on`].
#[derive(Clone, Debug, Serialize)]
pub struct ReplayRewrite {
    /// OID of the original commit.
    pub old: ObjectId,
    /// OID of the new commit (the replay's output).
    pub new: ObjectId,
}

/// Outcome of [`Repository::replay_commits_on`].
#[derive(Clone, Debug, Serialize)]
pub struct ReplayReport {
    /// Tip of the new history (the OID of the last replayed commit).
    /// When all steps drop, falls back to `onto`.
    pub new_tip: ObjectId,
    /// Per-commit rewrites — what each original turned into.
    pub rewrites: Vec<ReplayRewrite>,
    /// Paths that remain conflicted. Empty unless replay halted on a
    /// conflict.
    pub conflicted_paths: Vec<String>,
}

impl Repository {
    /// Replays `steps` on top of `onto`, returning the new tip and a
    /// rewrite log.
    pub fn replay_commits_on(
        &self,
        onto: ObjectId,
        steps: &[ObjectId],
        identity: &Identity,
        branch_label: &str,
    ) -> Result<ReplayReport, TenzenError> {
        let plan: Vec<ReplayStep> = steps
            .iter()
            .map(|oid| ReplayStep::Pick { commit_oid: *oid })
            .collect();
        self.replay_plan_on(onto, &plan, identity, branch_label)
    }

    /// Replays an arbitrary plan on top of `onto`. Plan steps may
    /// pick / reword / drop / squash.
    pub fn replay_plan_on(
        &self,
        onto: ObjectId,
        plan: &[ReplayStep],
        identity: &Identity,
        branch_label: &str,
    ) -> Result<ReplayReport, TenzenError> {
        let mut current_tip = onto;
        let mut rewrites: Vec<ReplayRewrite> = Vec::new();
        let mut pending_squash: Option<PendingSquash> = None;

        for step in plan {
            if step.skip() {
                continue;
            }
            let commit_oid = step.commit_oid();
            let commit = read_commit(self, commit_oid)?;
            let base_oid = commit.parents.first().copied();
            let base_tree = match base_oid {
                Some(p) => read_tree_entries(self, p)?,
                None => BTreeMap::new(),
            };
            let ours_tree = read_tree_entries(self, current_tip)?;
            let theirs_tree = read_tree_entries_from_tree(self, commit.tree)?;

            let merge = three_way_trees(
                self,
                &base_tree,
                &ours_tree,
                &theirs_tree,
                "base",
                branch_label,
                "replay",
            )?;
            if !merge.conflicts.is_empty() {
                let mut paths: Vec<String> =
                    merge.conflicts.iter().map(|c| c.path.clone()).collect();
                paths.sort();
                return Ok(ReplayReport {
                    new_tip: current_tip,
                    rewrites,
                    conflicted_paths: paths,
                });
            }

            // Squash: accumulate this commit's changes into the next
            // pick/reword/squash.
            if let ReplayStep::Squash { .. } = step {
                pending_squash = Some(PendingSquash {
                    tree: merge.tree,
                    message: maybe_append_message(
                        pending_squash.as_ref().map(|p| p.message.clone()),
                        &commit.message,
                    ),
                    first_old: pending_squash
                        .as_ref()
                        .map_or(commit_oid, |p| p.first_old),
                });
                continue;
            }

            // For non-squash steps that follow a squash, fold the
            // squash's tree into this step's outcome (latest wins).
            let (tree_oid, message, label_old) = if let Some(pending) = pending_squash.take() {
                let message = match step {
                    ReplayStep::Reword { new_message, .. } => new_message.clone(),
                    _ => maybe_append_message(Some(pending.message), &commit.message),
                };
                (merge.tree, message, pending.first_old)
            } else {
                let message = match step {
                    ReplayStep::Reword { new_message, .. } => new_message.clone(),
                    _ => commit.message.clone(),
                };
                (merge.tree, message, commit_oid)
            };

            // Preserve the change-id of the original commit we're
            // replaying so descendants tracked by change-id still
            // resolve correctly after rebase.
            let new_commit = self.build_replay_commit(
                tree_oid,
                vec![current_tip],
                identity,
                &message,
                commit.change_id,
            )?;
            rewrites.push(ReplayRewrite {
                old: label_old,
                new: new_commit,
            });
            current_tip = new_commit;
        }

        // A trailing squash without a follow-up step folds into the
        // last produced commit. If there's nothing to fold into, we
        // promote it to its own commit.
        if let Some(pending) = pending_squash {
            // Try to preserve the first squashed commit's change-id.
            let inherit = read_commit(self, pending.first_old)
                .ok()
                .and_then(|c| c.change_id);
            let new_commit = self.build_replay_commit(
                pending.tree,
                vec![current_tip],
                identity,
                &pending.message,
                inherit,
            )?;
            rewrites.push(ReplayRewrite {
                old: pending.first_old,
                new: new_commit,
            });
            current_tip = new_commit;
        }

        Ok(ReplayReport {
            new_tip: current_tip,
            rewrites,
            conflicted_paths: Vec::new(),
        })
    }
}

struct PendingSquash {
    tree: ObjectId,
    message: String,
    first_old: ObjectId,
}

fn maybe_append_message(previous: Option<String>, next: &str) -> String {
    match previous {
        Some(p) => {
            let mut out = p;
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push('\n');
            out.push_str(next);
            out
        }
        None => next.to_string(),
    }
}

fn read_commit(repo: &Repository, oid: ObjectId) -> Result<crate::object::Commit, TenzenError> {
    match repo.store().read(oid)? {
        Object::Commit(c) => Ok(c),
        other => Err(TenzenError::InvalidObject {
            context: "rebase: expect commit".to_string(),
            reason: format!("got {:?} at {oid}", other.kind()),
        }),
    }
}

fn read_tree_entries(
    repo: &Repository,
    commit_oid: ObjectId,
) -> Result<BTreeMap<String, (TreeEntryMode, ObjectId)>, TenzenError> {
    let commit = read_commit(repo, commit_oid)?;
    read_tree_entries_from_tree(repo, commit.tree)
}

fn read_tree_entries_from_tree(
    repo: &Repository,
    tree_oid: ObjectId,
) -> Result<BTreeMap<String, (TreeEntryMode, ObjectId)>, TenzenError> {
    let mut out: BTreeMap<String, (TreeEntryMode, ObjectId)> = BTreeMap::new();
    walk_tree(repo, tree_oid, "", &mut out)?;
    Ok(out)
}

fn walk_tree(
    repo: &Repository,
    tree_oid: ObjectId,
    prefix: &str,
    out: &mut BTreeMap<String, (TreeEntryMode, ObjectId)>,
) -> Result<(), TenzenError> {
    let tree = match repo.store().read(tree_oid)? {
        Object::Tree(t) => t,
        other => {
            return Err(TenzenError::InvalidObject {
                context: "rebase: read tree".to_string(),
                reason: format!("got {:?} at {tree_oid}", other.kind()),
            });
        }
    };
    for entry in tree.entries {
        let path = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        match entry.mode {
            TreeEntryMode::File | TreeEntryMode::Executable => {
                out.insert(path, (entry.mode, entry.oid));
            }
            TreeEntryMode::Tree => {
                walk_tree(repo, entry.oid, &path, out)?;
            }
        }
    }
    Ok(())
}

struct MergedTrees {
    tree: ObjectId,
    conflicts: Vec<ConflictEntry>,
}

fn three_way_trees(
    repo: &Repository,
    base: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
    ours: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
    theirs: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
    base_label: &str,
    ours_label: &str,
    theirs_label: &str,
) -> Result<MergedTrees, TenzenError> {
    let mut merged: BTreeMap<String, (TreeEntryMode, ObjectId)> = BTreeMap::new();
    let mut conflicts: Vec<ConflictEntry> = Vec::new();

    let all_paths: BTreeSet<&String> = base
        .keys()
        .chain(ours.keys())
        .chain(theirs.keys())
        .collect();

    for path in all_paths {
        let b = base.get(path).copied();
        let o = ours.get(path).copied();
        let t = theirs.get(path).copied();
        match (b, o, t) {
            (None | Some(_), None, None) => {}
            (_, Some(o), Some(t)) if o == t => {
                merged.insert(path.clone(), o);
            }
            (Some(b), Some(o), None) if b == o => {
                let _ = o;
            }
            (Some(b), None, Some(t)) if b == t => {
                let _ = t;
            }
            (Some(b), Some(o), Some(t)) if b == o => {
                merged.insert(path.clone(), t);
                let _ = o;
            }
            (Some(b), Some(o), Some(t)) if b == t => {
                merged.insert(path.clone(), o);
                let _ = t;
            }
            (None, Some(o), None) => {
                merged.insert(path.clone(), o);
            }
            (None, None, Some(t)) => {
                merged.insert(path.clone(), t);
            }
            (b_side, o_side, t_side) => {
                let _ = base_label;
                let result = repo.try_merge_path(
                    path,
                    b_side,
                    o_side,
                    t_side,
                    ours_label,
                    theirs_label,
                )?;
                match result {
                    crate::merge::MergePathResult::Clean(side) => {
                        merged.insert(path.clone(), side);
                    }
                    crate::merge::MergePathResult::Conflicted { marker_side, entry } => {
                        merged.insert(path.clone(), marker_side);
                        conflicts.push(entry);
                    }
                }
            }
        }
    }

    let tree_oid = repo.build_tree_from_flat_map(&merged)?;
    Ok(MergedTrees {
        tree: tree_oid,
        conflicts,
    })
}
