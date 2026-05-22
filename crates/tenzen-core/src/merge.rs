//! Three-way merge orchestration.
//!
//! [`Repository::merge`] computes the merge base, dispatches to one of
//! [`MergeKind::AlreadyUpToDate`], [`MergeKind::FastForward`],
//! [`MergeKind::ThreeWayClean`], [`MergeKind::ThreeWayConflicted`], or
//! [`MergeKind::Unrelated`], and on a true three-way merge delegates
//! the per-blob line merge to [`tenzen_diff::three_way_merge`].
//!
//! Conflicts are first-class objects: a conflicted path lives both in
//! the working tree (as a file with diff3 markers) and in the index
//! (as an [`crate::ConflictEntry`] plus an [`crate::IndexEntry`]
//! pointing at the marker blob). The repository never enters a "locked
//! merge state" — the next commit or `tz undo` is always free to run.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::Path;

use serde::Serialize;
use tenzen_diff::{three_way_merge, MergeLabels, MergeOutcome};

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::identity::Identity;
use crate::index::{ConflictEntry, ConflictSide, Index, IndexEntry};
use crate::io_ctx;
use crate::object::{Blob, Object, TreeEntryMode};
use crate::refs::HeadState;
use crate::repo::{mtime_ns_from, Repository};

/// How the merge classified itself.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeKind {
    /// The target tip is reachable from HEAD — no work was needed.
    AlreadyUpToDate,
    /// HEAD is reachable from the target — the ref was fast-forwarded,
    /// no merge commit was created.
    FastForward,
    /// True three-way merge with no conflicts; a merge commit was
    /// created.
    ThreeWayClean,
    /// True three-way merge with one or more conflicts. The merge
    /// commit was NOT created — `MERGE_HEAD` is set and the index
    /// carries conflict entries.
    ThreeWayConflicted,
    /// The two histories share no common ancestor and the caller did
    /// not pass `allow_unrelated = true`.
    Unrelated,
}

/// Outcome of [`Repository::merge`].
#[derive(Clone, Debug, Serialize)]
pub struct MergeReport {
    /// How the merge was classified.
    pub kind: MergeKind,
    /// Repository-relative paths still conflicted after the merge,
    /// sorted. Empty unless `kind == ThreeWayConflicted`.
    pub conflicted_paths: Vec<String>,
    /// OID of the merge commit, if one was created.
    pub commit_oid: Option<ObjectId>,
    /// Merge base, if any.
    pub base: Option<ObjectId>,
    /// OID of the merged-in branch tip.
    pub target: ObjectId,
}

/// Outcome of [`Repository::mark_resolved`].
#[derive(Clone, Debug, Serialize)]
pub struct ResolveReport {
    /// Repository-relative path that was resolved.
    pub path: String,
    /// Number of conflicts still pending in the index AFTER this
    /// resolve.
    pub remaining: usize,
}

impl Repository {
    /// Lowest common ancestor of `a` and `b`, or `None` when the two
    /// histories are unrelated.
    ///
    /// Walks ALL parent edges (so merges are followed correctly),
    /// unlike the first-parent walk used by `walk_history` for
    /// `tz history`. In the presence of multiple merge bases (criss-cross
    /// merges), the first BFS hit wins — sufficient for Phase 4.
    pub fn merge_base(&self, a: ObjectId, b: ObjectId) -> Result<Option<ObjectId>, TenzenError> {
        if a == b {
            return Ok(Some(a));
        }
        let ancestors_of_a = self.collect_ancestors(a);
        if ancestors_of_a.contains(&b) {
            return Ok(Some(b));
        }
        let mut queue: VecDeque<ObjectId> = VecDeque::new();
        let mut seen: HashSet<ObjectId> = HashSet::new();
        queue.push_back(b);
        seen.insert(b);
        while let Some(oid) = queue.pop_front() {
            if ancestors_of_a.contains(&oid) {
                return Ok(Some(oid));
            }
            if let Ok(Object::Commit(c)) = self.store().read(oid) {
                for parent in c.parents {
                    if seen.insert(parent) {
                        queue.push_back(parent);
                    }
                }
            }
        }
        Ok(None)
    }

    fn collect_ancestors(&self, start: ObjectId) -> HashSet<ObjectId> {
        let mut seen: HashSet<ObjectId> = HashSet::new();
        let mut stack: Vec<ObjectId> = vec![start];
        while let Some(oid) = stack.pop() {
            if !seen.insert(oid) {
                continue;
            }
            if let Ok(Object::Commit(c)) = self.store().read(oid) {
                for parent in c.parents {
                    if !seen.contains(&parent) {
                        stack.push(parent);
                    }
                }
            }
        }
        seen
    }

    /// Reads the current list of conflicts from the index.
    pub fn list_conflicts(&self) -> Result<Vec<ConflictEntry>, TenzenError> {
        let index = Index::load(self.root())?;
        Ok(index.conflicts.clone())
    }

    /// Marks a conflicted path as resolved.
    ///
    /// The current working-tree content is hashed as a blob, the index
    /// entry is updated to point at it, and the matching
    /// [`crate::ConflictEntry`] is removed. The user is expected to
    /// have edited the file (removing conflict markers) before calling
    /// this.
    ///
    /// Errors:
    /// - [`TenzenError::PathNotConflicted`] when `path` is not in the
    ///   conflict set.
    /// - [`TenzenError::IoAt`] when the file cannot be read.
    pub fn mark_resolved(&self, path: &Path) -> Result<ResolveReport, TenzenError> {
        let rel = path_to_repo_relative(self.root(), path)?;
        let mut index = Index::load(self.root())?;
        if index.get_conflict(&rel).is_none() {
            return Err(TenzenError::PathNotConflicted {
                path: path.to_path_buf(),
            });
        }
        let absolute = self.absolute_path(&rel);
        let bytes = io_ctx::read(&absolute)?;
        let meta = io_ctx::symlink_metadata(&absolute)?;
        let oid = self.store().write(&Object::Blob(Blob::new(bytes)))?;
        let mode = detect_mode_for_meta(&meta);
        index.upsert(IndexEntry {
            path: rel.clone(),
            oid,
            mode,
            size: meta.len(),
            mtime_ns: mtime_ns_from(&meta),
        });
        index.clear_conflict(&rel);
        let remaining = index.conflicts.len();
        index.save(self.root())?;
        Ok(ResolveReport {
            path: rel,
            remaining,
        })
    }

    /// Merges `branch_name` into the current branch.
    ///
    /// See [`MergeKind`] for the outcomes. Errors:
    /// - [`TenzenError::MergeInProgress`] when `MERGE_HEAD` is already set.
    /// - [`TenzenError::UnbornHead`] when HEAD has no commit yet.
    /// - [`TenzenError::BranchNotFound`] when `branch_name` doesn't exist.
    /// - [`TenzenError::UncommittedChanges`] when the worktree is dirty.
    /// - [`TenzenError::MergeUnrelated`] when there is no common
    ///   ancestor and `allow_unrelated` is `false`.
    pub fn merge(
        &self,
        branch_name: &str,
        identity: &Identity,
        allow_unrelated: bool,
    ) -> Result<MergeReport, TenzenError> {
        if self.read_merge_head()?.is_some() {
            return Err(TenzenError::MergeInProgress);
        }
        let head = self.refs().read_head()?;
        let head_oid = match &head {
            HeadState::Symref {
                target: Some(oid), ..
            }
            | HeadState::Detached(oid) => *oid,
            HeadState::Symref { target: None, .. } => return Err(TenzenError::UnbornHead),
        };
        let target_oid =
            self.refs()
                .read_branch(branch_name)?
                .ok_or_else(|| TenzenError::BranchNotFound {
                    name: branch_name.to_string(),
                })?;

        if head_oid == target_oid {
            return Ok(MergeReport {
                kind: MergeKind::AlreadyUpToDate,
                conflicted_paths: Vec::new(),
                commit_oid: None,
                base: Some(head_oid),
                target: target_oid,
            });
        }

        self.require_clean_worktree()?;

        let base = self.merge_base(head_oid, target_oid)?;

        if base == Some(target_oid) {
            return Ok(MergeReport {
                kind: MergeKind::AlreadyUpToDate,
                conflicted_paths: Vec::new(),
                commit_oid: None,
                base,
                target: target_oid,
            });
        }

        if base == Some(head_oid) {
            self.fast_forward_to(&head, target_oid)?;
            return Ok(MergeReport {
                kind: MergeKind::FastForward,
                conflicted_paths: Vec::new(),
                commit_oid: None,
                base,
                target: target_oid,
            });
        }

        if base.is_none() && !allow_unrelated {
            return Err(TenzenError::MergeUnrelated { tip: target_oid });
        }

        self.three_way(head_oid, target_oid, base, branch_name, identity)
    }

    fn fast_forward_to(&self, head: &HeadState, target: ObjectId) -> Result<(), TenzenError> {
        let current = match head {
            HeadState::Symref {
                target: Some(oid), ..
            }
            | HeadState::Detached(oid) => Some(*oid),
            HeadState::Symref { target: None, .. } => None,
        };
        let old_tree = self.head_tree_entries(current)?;
        let new_tree = self.head_tree_entries(Some(target))?;
        let _ = self.apply_tree_to_worktree(&old_tree, &new_tree)?;
        let mut index = Index::empty();
        for (path, (mode, oid)) in &new_tree {
            let absolute = self.absolute_path(path);
            let meta = io_ctx::symlink_metadata(&absolute)?;
            index.upsert(IndexEntry {
                path: path.clone(),
                oid: *oid,
                mode: *mode,
                size: meta.len(),
                mtime_ns: mtime_ns_from(&meta),
            });
        }
        index.save(self.root())?;
        match head {
            HeadState::Symref { branch, .. } => self.refs().write_branch(branch, target)?,
            HeadState::Detached(_) => self.refs().write_head_detached(target)?,
        }
        Ok(())
    }

    fn three_way(
        &self,
        head_oid: ObjectId,
        target_oid: ObjectId,
        base: Option<ObjectId>,
        branch_name: &str,
        identity: &Identity,
    ) -> Result<MergeReport, TenzenError> {
        let base_tree = self.head_tree_entries(base)?;
        let ours_tree = self.head_tree_entries(Some(head_oid))?;
        let theirs_tree = self.head_tree_entries(Some(target_oid))?;

        let ours_label = current_branch_label(self)?;
        let theirs_label = branch_name.to_string();
        let mut conflicts: Vec<ConflictEntry> = Vec::new();
        let mut merged: BTreeMap<String, (TreeEntryMode, ObjectId)> = BTreeMap::new();

        let all_paths: BTreeSet<&String> = base_tree
            .keys()
            .chain(ours_tree.keys())
            .chain(theirs_tree.keys())
            .collect();

        for path in all_paths {
            let base_side = base_tree.get(path).copied();
            let ours_side = ours_tree.get(path).copied();
            let theirs_side = theirs_tree.get(path).copied();

            match (base_side, ours_side, theirs_side) {
                // Both ours and theirs absent — file is gone.
                (None | Some(_), None, None) => {}

                // Same content + mode on both surviving sides.
                (_, Some(o), Some(t)) if o == t => {
                    merged.insert(path.clone(), o);
                }

                // Ours kept base verbatim, theirs deleted → delete.
                (Some(b), Some(o), None) if b == o => {
                    let _ = o;
                }

                // Theirs kept base verbatim, ours deleted → delete.
                (Some(b), None, Some(t)) if b == t => {
                    let _ = t;
                }

                // Ours unchanged from base; theirs changed → take theirs.
                (Some(b), Some(o), Some(t)) if b == o => {
                    merged.insert(path.clone(), t);
                    let _ = o;
                }

                // Theirs unchanged from base; ours changed → keep ours.
                (Some(b), Some(o), Some(t)) if b == t => {
                    merged.insert(path.clone(), o);
                    let _ = t;
                }

                // Pure add by ours.
                (None, Some(o), None) => {
                    merged.insert(path.clone(), o);
                }

                // Pure add by theirs.
                (None, None, Some(t)) => {
                    merged.insert(path.clone(), t);
                }

                // Everything else: content-level three-way merge.
                (b, o, t) => {
                    let result = self.try_merge_path(path, b, o, t, &ours_label, &theirs_label)?;
                    match result {
                        MergePathResult::Clean(side) => {
                            merged.insert(path.clone(), side);
                        }
                        MergePathResult::Conflicted { marker_side, entry } => {
                            merged.insert(path.clone(), marker_side);
                            conflicts.push(entry);
                        }
                    }
                }
            }
        }

        // Materialise merged tree into the worktree (writes/updates/deletes).
        let current_tree = self.head_tree_entries(Some(head_oid))?;
        self.apply_tree_to_worktree(&current_tree, &merged)?;

        // Rebuild the index from the merged map and record conflicts.
        let mut index = Index::empty();
        for (path, (mode, oid)) in &merged {
            let absolute = self.absolute_path(path);
            let meta = io_ctx::symlink_metadata(&absolute)?;
            index.upsert(IndexEntry {
                path: path.clone(),
                oid: *oid,
                mode: *mode,
                size: meta.len(),
                mtime_ns: mtime_ns_from(&meta),
            });
        }
        for conflict in &conflicts {
            index.record_conflict(conflict.clone());
        }
        index.save(self.root())?;

        if conflicts.is_empty() {
            let tree_oid = self.build_tree_from_index(&index)?;
            let message = format!("Merge branch {branch_name:?}");
            let commit_oid =
                self.commit_merge(tree_oid, vec![head_oid, target_oid], &message, identity)?;
            Ok(MergeReport {
                kind: MergeKind::ThreeWayClean,
                conflicted_paths: Vec::new(),
                commit_oid: Some(commit_oid),
                base,
                target: target_oid,
            })
        } else {
            self.write_merge_head(target_oid)?;
            let mut conflicted_paths: Vec<String> =
                conflicts.iter().map(|c| c.path.clone()).collect();
            conflicted_paths.sort();
            Ok(MergeReport {
                kind: MergeKind::ThreeWayConflicted,
                conflicted_paths,
                commit_oid: None,
                base,
                target: target_oid,
            })
        }
    }

    /// Performs a content-level three-way merge for one path.
    ///
    /// Public to the crate so the rebase engine can reuse the same
    /// blob-merging logic. Both [`Self::three_way`] and
    /// [`crate::Repository::replay_plan_on`] call this.
    pub(crate) fn try_merge_path(
        &self,
        path: &str,
        base: Option<(TreeEntryMode, ObjectId)>,
        ours: Option<(TreeEntryMode, ObjectId)>,
        theirs: Option<(TreeEntryMode, ObjectId)>,
        ours_label: &str,
        theirs_label: &str,
    ) -> Result<MergePathResult, TenzenError> {
        let read_blob = |oid: ObjectId| -> Result<Vec<u8>, TenzenError> {
            match self.store().read(oid)? {
                Object::Blob(b) => Ok(b.data),
                other => Err(TenzenError::InvalidObject {
                    context: format!("merge: blob for {path}"),
                    reason: format!("expected blob, got {:?}", other.kind()),
                }),
            }
        };

        let base_bytes = match base {
            Some((_, oid)) => read_blob(oid)?,
            None => Vec::new(),
        };
        let ours_bytes = match ours {
            Some((_, oid)) => read_blob(oid)?,
            None => Vec::new(),
        };
        let theirs_bytes = match theirs {
            Some((_, oid)) => read_blob(oid)?,
            None => Vec::new(),
        };

        let labels = MergeLabels::new("base", ours_label.to_string(), theirs_label.to_string());
        let outcome = three_way_merge(&base_bytes, &ours_bytes, &theirs_bytes, &labels);

        // Mode: prefer ours's mode, then theirs's, then base's; default to File.
        let pick_mode = ours
            .map(|(m, _)| m)
            .or_else(|| theirs.map(|(m, _)| m))
            .or_else(|| base.map(|(m, _)| m))
            .unwrap_or(TreeEntryMode::File);

        match outcome {
            MergeOutcome::Clean { bytes } => {
                let oid = self.store().write(&Object::Blob(Blob::new(bytes)))?;
                Ok(MergePathResult::Clean((pick_mode, oid)))
            }
            MergeOutcome::Conflicted { bytes, .. } => {
                let marker_oid = self.store().write(&Object::Blob(Blob::new(bytes)))?;
                Ok(MergePathResult::Conflicted {
                    marker_side: (pick_mode, marker_oid),
                    entry: ConflictEntry {
                        path: path.to_string(),
                        base: base.map(|(m, o)| ConflictSide { mode: m, oid: o }),
                        ours: ours.map(|(m, o)| ConflictSide { mode: m, oid: o }),
                        theirs: theirs.map(|(m, o)| ConflictSide { mode: m, oid: o }),
                        ours_label: ours_label.to_string(),
                        theirs_label: theirs_label.to_string(),
                    },
                })
            }
        }
    }
}

/// Output of [`Repository::try_merge_path`] — either a clean merged
/// blob or a conflicted marker blob plus the conflict descriptor.
pub(crate) enum MergePathResult {
    Clean((TreeEntryMode, ObjectId)),
    Conflicted {
        marker_side: (TreeEntryMode, ObjectId),
        entry: ConflictEntry,
    },
}

fn current_branch_label(repo: &Repository) -> Result<String, TenzenError> {
    match repo.refs().read_head()? {
        HeadState::Symref { branch, .. } => Ok(branch),
        HeadState::Detached(_) => Ok("HEAD".to_string()),
    }
}

fn path_to_repo_relative(repo_root: &Path, input: &Path) -> Result<String, TenzenError> {
    let absolute = if input.is_absolute() {
        input.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|source| TenzenError::IoAt {
                path: input.to_path_buf(),
                source,
            })?
            .join(input)
    };
    let normalised =
        normalise_lexically(&absolute).ok_or_else(|| TenzenError::PathOutsideRepo {
            path: input.to_path_buf(),
        })?;
    let canonical_root = repo_root
        .canonicalize()
        .map_err(|source| TenzenError::IoAt {
            path: repo_root.to_path_buf(),
            source,
        })?;
    let rel =
        normalised
            .strip_prefix(&canonical_root)
            .map_err(|_| TenzenError::PathOutsideRepo {
                path: input.to_path_buf(),
            })?;

    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        match comp {
            std::path::Component::Normal(os) => {
                let s = os.to_str().ok_or_else(|| TenzenError::PathOutsideRepo {
                    path: input.to_path_buf(),
                })?;
                parts.push(s.to_string());
            }
            std::path::Component::CurDir => {}
            _ => {
                return Err(TenzenError::PathOutsideRepo {
                    path: input.to_path_buf(),
                });
            }
        }
    }
    Ok(parts.join("/"))
}

fn normalise_lexically(path: &Path) -> Option<std::path::PathBuf> {
    let mut out = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::Prefix(p) => out.push(p.as_os_str()),
            std::path::Component::RootDir => out.push(comp.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            std::path::Component::Normal(name) => out.push(name),
        }
    }
    Some(out)
}

fn detect_mode_for_meta(meta: &std::fs::Metadata) -> TreeEntryMode {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.permissions().mode() & 0o111 != 0 {
            return TreeEntryMode::Executable;
        }
    }
    let _ = meta;
    TreeEntryMode::File
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn fixed_identity() -> Identity {
        Identity::with_time(
            "Alice".to_string(),
            "alice@example.com".to_string(),
            1_700_000_000,
        )
    }

    fn write_file(path: &Path, body: &[u8]) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(path, body).unwrap();
    }

    fn commit_one(repo: &Repository, path: &str, body: &[u8], msg: &str) -> ObjectId {
        write_file(&repo.root().join(path), body);
        repo.stage(&[repo.root().join(path).as_path()]).unwrap();
        repo.commit(msg, &fixed_identity()).unwrap()
    }

    #[test]
    fn merge_base_linear_history() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let a = commit_one(&repo, "a.txt", b"a\n", "first\n");
        let b = commit_one(&repo, "b.txt", b"b\n", "second\n");
        let base = repo.merge_base(a, b).unwrap();
        assert_eq!(base, Some(a));
    }

    #[test]
    fn merge_base_unrelated_histories_is_none() {
        let tmp_a = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp_a.path()).unwrap();
        let a = commit_one(&repo, "a.txt", b"a\n", "init\n");

        // Create a second commit that doesn't share parentage with `a`
        // (by stomping HEAD detached at a synthetic OID is hard; easier
        // to commit on a fresh branch with no ancestor).
        // We simulate "unrelated" by checking merge_base on a phantom
        // OID (no parents tracked).
        let phantom = ObjectId::hash_bytes(b"unrelated-tip");
        assert_eq!(repo.merge_base(a, phantom).unwrap(), None);
    }

    #[test]
    fn merge_already_up_to_date() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let a = commit_one(&repo, "a.txt", b"a\n", "first\n");
        repo.create_branch("feat", Some(a)).unwrap();
        let report = repo.merge("feat", &fixed_identity(), false).unwrap();
        assert_eq!(report.kind, MergeKind::AlreadyUpToDate);
        assert!(report.commit_oid.is_none());
    }

    #[test]
    fn merge_fast_forward() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let a = commit_one(&repo, "a.txt", b"a\n", "first\n");
        // Create a branch at a, switch, commit on it, switch back.
        repo.create_branch("feat", Some(a)).unwrap();
        repo.switch_branch("feat").unwrap();
        commit_one(&repo, "b.txt", b"b\n", "second\n");
        repo.switch_branch("main").unwrap();
        // Now main is at `a`; merging feat fast-forwards.
        let report = repo.merge("feat", &fixed_identity(), false).unwrap();
        assert_eq!(report.kind, MergeKind::FastForward);
        assert!(report.commit_oid.is_none());
        assert!(repo.root().join("b.txt").is_file());
    }

    #[test]
    fn merge_three_way_clean() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "shared.txt", b"shared\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        commit_one(&repo, "feat.txt", b"feat\n", "feat side\n");
        repo.switch_branch("main").unwrap();
        commit_one(&repo, "main.txt", b"main\n", "main side\n");
        let report = repo.merge("feat", &fixed_identity(), false).unwrap();
        assert_eq!(report.kind, MergeKind::ThreeWayClean);
        assert!(report.commit_oid.is_some());
        assert!(repo.root().join("feat.txt").is_file());
        assert!(repo.root().join("main.txt").is_file());
    }

    #[test]
    fn merge_three_way_conflicted_sets_merge_head_and_index_conflicts() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "f.txt", b"line1\nline2\nline3\n", "base\n");
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        commit_one(&repo, "f.txt", b"line1\nFEAT\nline3\n", "feat\n");
        repo.switch_branch("main").unwrap();
        commit_one(&repo, "f.txt", b"line1\nMAIN\nline3\n", "main\n");
        let report = repo.merge("feat", &fixed_identity(), false).unwrap();
        assert_eq!(report.kind, MergeKind::ThreeWayConflicted);
        assert!(report.commit_oid.is_none());
        assert_eq!(report.conflicted_paths, vec!["f.txt".to_string()]);
        assert_eq!(repo.read_merge_head().unwrap(), Some(report.target));
        let file = std::fs::read_to_string(repo.root().join("f.txt")).unwrap();
        assert!(file.contains("<<<<<<<"));
        assert!(file.contains(">>>>>>>"));
    }

    #[test]
    fn merge_refuses_when_merge_in_progress() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "f.txt", b"x\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        let other = repo.refs().read_branch("feat").unwrap().unwrap();
        repo.write_merge_head(other).unwrap();
        let err = repo.merge("feat", &fixed_identity(), false).unwrap_err();
        assert!(matches!(err, TenzenError::MergeInProgress));
    }

    #[test]
    fn mark_resolved_clears_conflict_and_restages() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "f.txt", b"line1\nline2\nline3\n", "base\n");
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        commit_one(&repo, "f.txt", b"line1\nFEAT\nline3\n", "feat\n");
        repo.switch_branch("main").unwrap();
        commit_one(&repo, "f.txt", b"line1\nMAIN\nline3\n", "main\n");
        repo.merge("feat", &fixed_identity(), false).unwrap();
        // Resolve by writing a clean version.
        write_file(&repo.root().join("f.txt"), b"line1\nRESOLVED\nline3\n");
        let report = repo.mark_resolved(&repo.root().join("f.txt")).unwrap();
        assert_eq!(report.path, "f.txt");
        assert_eq!(report.remaining, 0);
        assert!(repo.list_conflicts().unwrap().is_empty());
    }

    #[test]
    fn mark_resolved_errors_on_non_conflicted_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "f.txt", b"x\n", "init\n");
        let err = repo.mark_resolved(&repo.root().join("f.txt")).unwrap_err();
        assert!(matches!(err, TenzenError::PathNotConflicted { .. }));
    }

    #[test]
    fn merge_unrelated_refused_by_default() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        // Create a synthetic "unrelated" branch by writing a ref to a
        // hand-crafted commit with no parents and a tree we can write.
        // For simplicity, we write a branch ref to a hash that does
        // not exist in the store and rely on merge_base returning None.
        // (merge will then refuse to read the bad target — but the
        // unrelated dispatch fires first since base is None.) We need
        // a real commit with no shared parent: easier to commit on
        // a fresh branch starting from a detached HEAD with a tree
        // that has no shared blob — actually, any branch we make from
        // HEAD will share an ancestor. So we just verify the error
        // path with a phantom OID stored as a branch ref via a direct
        // ref write.
        let phantom = ObjectId::hash_bytes(b"no-ancestor");
        repo.refs().write_branch("ghost", phantom).unwrap();
        // merge() goes through merge_base which returns None, then it
        // reads target_oid and dispatches to three_way — but
        // three_way reads the target's tree which doesn't exist and
        // would fail. So we test the `MergeUnrelated` shortcut by
        // setting allow_unrelated=false and observing that the error
        // is `MergeUnrelated`, not a later object-not-found error.
        let err = repo.merge("ghost", &fixed_identity(), false).unwrap_err();
        assert!(matches!(err, TenzenError::MergeUnrelated { .. }));
    }
}
