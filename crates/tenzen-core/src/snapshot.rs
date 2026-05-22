//! State snapshots used by the operation log.
//!
//! A [`RefSnapshot`] captures everything the operation log needs to roll
//! the repository forward or backward: the HEAD ref, the full set of
//! branch refs, and the staging index. The working tree is *not*
//! captured — it is rebuilt by replaying the diff between the HEAD
//! tree and the snapshot's HEAD tree (the same machinery
//! [`Repository::switch_branch`] uses).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::config::RepoConfig;
use crate::dependencies::{DependencyLock, DependencyManifest};
use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::index::Index;
use crate::index::IndexEntry;
use crate::io_ctx;
use crate::large_policy::LargePolicyConfig;
use crate::object::{Object, TreeEntryMode};
use crate::refs::HeadState;
use crate::repo::{mtime_ns_from, Repository};

/// State of HEAD captured in a [`RefSnapshot`].
///
/// Mirrors [`HeadState`] but is `Serialize`/`Deserialize`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HeadSnapshot {
    /// HEAD points at a branch by name. `target` is the OID it resolves
    /// to, or `None` if the branch ref doesn't exist yet.
    Symref {
        /// Short branch name (e.g. `"main"`).
        branch: String,
        /// OID the branch ref resolves to, if any.
        target: Option<ObjectId>,
    },
    /// HEAD is detached at a specific commit OID.
    Detached {
        /// The detached commit OID.
        target: ObjectId,
    },
}

impl From<HeadState> for HeadSnapshot {
    fn from(state: HeadState) -> Self {
        match state {
            HeadState::Symref { branch, target } => Self::Symref { branch, target },
            HeadState::Detached(target) => Self::Detached { target },
        }
    }
}

/// Full repository state captured at a point in time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefSnapshot {
    /// HEAD state at snapshot time.
    pub head: HeadSnapshot,
    /// All branch refs by short name (e.g. `"main"`, `"feat/x"`).
    pub branches: BTreeMap<String, ObjectId>,
    /// Full staging index at snapshot time.
    pub index: Index,
    /// `MERGE_HEAD` content, if a merge was in progress.
    #[serde(default)]
    pub merge_head: Option<ObjectId>,
    /// Remote-tracking refs at snapshot time, keyed by remote name then
    /// branch name (e.g. `remote_branches["origin"]["main"]`).
    ///
    /// Defaults to empty so snapshots written by older Tenzens (pre Phase 5)
    /// deserialise without remote refs.
    #[serde(default)]
    pub remote_branches: BTreeMap<String, BTreeMap<String, ObjectId>>,
    /// `.tenzen/large.toml` at snapshot time. `None` means the file did
    /// not exist (or could not be read); restoring will erase the
    /// file. Defaults to `None` for pre-Phase-6 snapshots.
    #[serde(default)]
    pub large_policy: Option<LargePolicyConfig>,
    /// `.tenzen/dependencies.toml` at snapshot time, if it existed.
    /// Defaults to `None` for pre-Phase-7 snapshots.
    #[serde(default)]
    pub dependencies: Option<DependencyManifest>,
    /// `tenzen.lock` at snapshot time, if it existed. Defaults to
    /// `None` for pre-Phase-7 snapshots.
    #[serde(default)]
    pub dependency_lock: Option<DependencyLock>,
    /// `.tenzen/config` at snapshot time, if it existed. Captured so
    /// that operations like `tz config signing on` are undo-able.
    /// Defaults to `None` for pre-Phase-7 snapshots.
    #[serde(default)]
    pub config: Option<RepoConfig>,
}

/// Outcome of [`Repository::apply_snapshot`].
#[derive(Clone, Debug, Default, Serialize)]
pub struct ApplyReport {
    /// Number of working-tree files created during the apply.
    pub files_added: usize,
    /// Number of working-tree files overwritten during the apply.
    pub files_updated: usize,
    /// Number of working-tree files removed during the apply.
    pub files_removed: usize,
    /// Branch refs created or updated to match the snapshot.
    pub branches_updated: usize,
    /// Branch refs deleted because they were absent from the snapshot.
    pub branches_removed: usize,
}

impl Repository {
    /// Captures the current state of HEAD, branches, the index, and
    /// any in-progress merge.
    pub fn snapshot_state(&self) -> Result<RefSnapshot, TenzenError> {
        let head = self.refs().read_head()?.into();
        let mut branches = BTreeMap::new();
        for branch in self.refs().list_branches()? {
            if let Some(oid) = branch.target {
                branches.insert(branch.name, oid);
            }
        }
        let mut remote_branches: BTreeMap<String, BTreeMap<String, ObjectId>> = BTreeMap::new();
        for remote in self.refs().list_remotes()? {
            let mut per_remote = BTreeMap::new();
            for branch in self.refs().list_remote_branches(&remote)? {
                if let Some(oid) = branch.target {
                    per_remote.insert(branch.name, oid);
                }
            }
            if !per_remote.is_empty() {
                remote_branches.insert(remote, per_remote);
            }
        }
        let index = Index::load(self.root())?;
        let merge_head = self.read_merge_head()?;
        // Capture `.tenzen/large.toml`, if it exists. We store `None`
        // when the file is absent so undo can faithfully remove a
        // freshly-created policy file.
        let large_path = LargePolicyConfig::path_in(self.root());
        let large_policy = if io_ctx::try_exists(&large_path)? {
            Some(LargePolicyConfig::load(self.root())?)
        } else {
            None
        };
        // Capture `.tenzen/dependencies.toml` and `tenzen.lock` with the
        // same "None means file absent" semantics.
        let deps_path = DependencyManifest::path_in(self.root());
        let dependencies = if io_ctx::try_exists(&deps_path)? {
            Some(DependencyManifest::load(self.root())?)
        } else {
            None
        };
        let lock_path = DependencyLock::path_in(self.root());
        let dependency_lock = if io_ctx::try_exists(&lock_path)? {
            Some(DependencyLock::load(self.root())?)
        } else {
            None
        };
        let config_path = self.root().join(".tenzen").join("config");
        let config = if io_ctx::try_exists(&config_path)? {
            Some(RepoConfig::load(self.root())?)
        } else {
            None
        };
        Ok(RefSnapshot {
            head,
            branches,
            index,
            merge_head,
            remote_branches,
            large_policy,
            dependencies,
            dependency_lock,
            config,
        })
    }

    /// Restores HEAD, refs, the index, and the working tree to match
    /// `snapshot`.
    ///
    /// The working tree is reshaped so that every file in the
    /// snapshot's tracked set (HEAD tree ∪ staged index) is present
    /// with the appropriate content, and every file in the current
    /// tracked set but absent from the snapshot's is removed. Untracked
    /// files (in the working tree but in neither HEAD nor the current
    /// index) are preserved.
    ///
    /// Per the Phase 3 "universal undo" guarantee in `tenzen.md`, this
    /// function does **not** block on uncommitted changes — callers who
    /// want that should perform their own [`Repository::status`] check
    /// up front. Dirty content for files the snapshot is about to
    /// rewrite will be lost.
    pub fn apply_snapshot(&self, snapshot: &RefSnapshot) -> Result<ApplyReport, TenzenError> {
        // The "tracked set" used to drive worktree updates is the union
        // of HEAD's tree and the index — that way files staged but not
        // yet committed (or committed but not yet staged-for-deletion)
        // are accounted for correctly.
        let current_head_oid = match self.refs().read_head()? {
            HeadState::Symref { target, .. } => target,
            HeadState::Detached(oid) => Some(oid),
        };
        let target_head_oid = snapshot_head_oid(snapshot);
        let current_index = Index::load(self.root())?;
        let current_tracked =
            tracked_union(&self.head_tree_entries(current_head_oid)?, &current_index);
        let target_tracked =
            tracked_union(&self.head_tree_entries(target_head_oid)?, &snapshot.index);

        // Restore the large-file / sparse policy BEFORE applying the
        // tree, so the apply consults the right rules.
        restore_large_policy(self.root(), snapshot.large_policy.as_ref())?;
        // Restore dependency manifest + lockfile. These do not interact
        // with the working-tree apply step, so order between them and
        // the large-policy restore is arbitrary.
        restore_dependency_manifest(self.root(), snapshot.dependencies.as_ref())?;
        restore_dependency_lock(self.root(), snapshot.dependency_lock.as_ref())?;
        // Restore `.tenzen/config` (the signing table, remotes, user info).
        restore_config(self.root(), snapshot.config.as_ref())?;

        let (files_added, files_updated, files_removed) =
            self.apply_tree_to_worktree(&current_tracked, &target_tracked)?;

        // Rewrite the index from the snapshot. Refresh mtime/size for
        // entries that landed on disk so subsequent `status` calls
        // don't see false modifications.
        let mut restored_index = snapshot.index.clone();
        for entry in &mut restored_index.entries {
            let absolute = self.absolute_path(&entry.path);
            if let Ok(meta) = io_ctx::symlink_metadata(&absolute) {
                entry.mtime_ns = mtime_ns_from(&meta);
                entry.size = meta.len();
            }
        }
        restored_index.save(self.root())?;

        // Reconcile branch refs: delete branches missing from the
        // snapshot, write/overwrite the rest.
        let mut branches_updated = 0usize;
        let mut branches_removed = 0usize;
        let current_branches: BTreeSet<String> = self
            .refs()
            .list_branches()?
            .into_iter()
            .map(|b| b.name)
            .collect();
        for name in &current_branches {
            if !snapshot.branches.contains_key(name) {
                self.refs().delete_branch(name)?;
                branches_removed += 1;
            }
        }
        for (name, oid) in &snapshot.branches {
            let needs_write = match self.refs().read_branch(name) {
                Ok(Some(current)) => current != *oid,
                Ok(None) | Err(_) => true,
            };
            if needs_write {
                self.refs().write_branch(name, *oid)?;
                branches_updated += 1;
            }
        }

        // Reconcile remote-tracking refs the same way we did local branches.
        // Done after local branches but before MERGE_HEAD so the order
        // mirrors `snapshot_state`'s population order.
        let mut current_remotes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for remote in self.refs().list_remotes()? {
            let entries: BTreeSet<String> = self
                .refs()
                .list_remote_branches(&remote)?
                .into_iter()
                .map(|b| b.name)
                .collect();
            current_remotes.insert(remote, entries);
        }
        for (remote, branches) in &current_remotes {
            let target = snapshot.remote_branches.get(remote);
            for branch in branches {
                if !target.is_some_and(|m| m.contains_key(branch)) {
                    self.refs().delete_remote_branch(remote, branch)?;
                }
            }
        }
        for (remote, branches) in &snapshot.remote_branches {
            for (branch, oid) in branches {
                let needs_write = match self.refs().read_remote_branch(remote, branch) {
                    Ok(Some(current)) => current != *oid,
                    Ok(None) | Err(_) => true,
                };
                if needs_write {
                    self.refs().write_remote_branch(remote, branch, *oid)?;
                }
            }
        }

        // Restore MERGE_HEAD to match the snapshot. Done before HEAD
        // so an interrupted apply leaves the merge state consistent
        // with HEAD (i.e. the worktree is still on the pre-apply tip
        // but MERGE_HEAD reflects "we were mid-merge").
        match snapshot.merge_head {
            Some(oid) => self.write_merge_head(oid)?,
            None => self.clear_merge_head()?,
        }

        // Restore HEAD last so an interrupted apply leaves the ref store
        // partially restored but with HEAD still pointing at the old tip.
        match &snapshot.head {
            HeadSnapshot::Symref { branch, .. } => {
                self.refs().write_head_symref(branch)?;
            }
            HeadSnapshot::Detached { target } => {
                self.refs().write_head_detached(*target)?;
            }
        }

        Ok(ApplyReport {
            files_added,
            files_updated,
            files_removed,
            branches_updated,
            branches_removed,
        })
    }
}

/// Writes `policy` to `.tenzen/large.toml`, or removes the file when
/// `policy` is `None`. Missing-file removal is a no-op.
fn restore_large_policy(
    repo_root: &std::path::Path,
    policy: Option<&LargePolicyConfig>,
) -> Result<(), TenzenError> {
    let large_path = LargePolicyConfig::path_in(repo_root);
    match policy {
        Some(policy) => policy.save(repo_root),
        None => match std::fs::remove_file(&large_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(TenzenError::IoAt {
                path: large_path,
                source,
            }),
        },
    }
}

/// Restores `.tenzen/dependencies.toml` to match `manifest`.
fn restore_dependency_manifest(
    repo_root: &std::path::Path,
    manifest: Option<&DependencyManifest>,
) -> Result<(), TenzenError> {
    let path = DependencyManifest::path_in(repo_root);
    match manifest {
        Some(m) => m.save(repo_root),
        None => remove_file_if_present(&path),
    }
}

/// Restores `tenzen.lock` (at the repo root) to match `lock`.
fn restore_dependency_lock(
    repo_root: &std::path::Path,
    lock: Option<&DependencyLock>,
) -> Result<(), TenzenError> {
    let path = DependencyLock::path_in(repo_root);
    match lock {
        Some(l) => l.save(repo_root),
        None => remove_file_if_present(&path),
    }
}

/// Restores `.tenzen/config` to match `config`. `None` removes the file.
fn restore_config(
    repo_root: &std::path::Path,
    config: Option<&RepoConfig>,
) -> Result<(), TenzenError> {
    let path = repo_root.join(".tenzen").join("config");
    match config {
        Some(c) => c.save(repo_root),
        None => remove_file_if_present(&path),
    }
}

/// Best-effort file removal: missing files are not an error.
fn remove_file_if_present(path: &std::path::Path) -> Result<(), TenzenError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(TenzenError::IoAt {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn snapshot_head_oid(snapshot: &RefSnapshot) -> Option<ObjectId> {
    match &snapshot.head {
        HeadSnapshot::Symref { target, .. } => *target,
        HeadSnapshot::Detached { target } => Some(*target),
    }
}

/// Union of a HEAD tree and an index, with index entries winning when
/// the same path exists in both (the index reflects staged changes).
fn tracked_union(
    head: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
    index: &Index,
) -> BTreeMap<String, (TreeEntryMode, ObjectId)> {
    let mut out = head.clone();
    for entry in &index.entries {
        out.insert(entry.path.clone(), (entry.mode, entry.oid));
    }
    out
}

// Keeps the `IndexEntry`/`Object` imports live even if reorganisation
// momentarily drops a use site.
#[allow(dead_code)]
fn _markers(_e: &IndexEntry, _o: &Object) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;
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

    #[test]
    fn snapshot_captures_head_branches_and_index() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"a\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        let head_oid = repo.commit("init\n", &fixed_identity()).unwrap();
        repo.create_branch("feat", None).unwrap();

        let snap = repo.snapshot_state().unwrap();
        match &snap.head {
            HeadSnapshot::Symref { branch, target } => {
                assert_eq!(branch, "main");
                assert_eq!(*target, Some(head_oid));
            }
            HeadSnapshot::Detached { .. } => panic!("expected symref"),
        }
        assert_eq!(snap.branches.get("main"), Some(&head_oid));
        assert_eq!(snap.branches.get("feat"), Some(&head_oid));
        assert_eq!(snap.index.entries.len(), 1);
        assert_eq!(snap.index.entries[0].path, "a.txt");
    }

    #[test]
    fn apply_snapshot_restores_refs_and_worktree() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        // Snapshot S0 = empty repo with the unborn `main`.
        let s0 = repo.snapshot_state().unwrap();

        // Make a commit.
        write_file(&repo.root().join("a.txt"), b"hello\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        repo.commit("first\n", &fixed_identity()).unwrap();
        assert!(repo.root().join("a.txt").is_file());

        // Apply S0: working tree should revert, branch ref disappear,
        // index should be empty.
        let report = repo.apply_snapshot(&s0).unwrap();
        assert_eq!(report.files_removed, 1);
        assert!(!repo.root().join("a.txt").is_file());
        assert!(repo.refs().read_branch("main").unwrap().is_none());
        assert!(Index::load(repo.root()).unwrap().entries.is_empty());
    }

    #[test]
    fn apply_snapshot_overwrites_dirty_tracked_content() {
        // Phase 3 trades dirty-tree safety for the "undo always works"
        // guarantee in tenzen.md. Dirty content is silently overwritten
        // when the snapshot wants a different version of the file.
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"v1\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        repo.commit("init\n", &fixed_identity()).unwrap();
        let snap = repo.snapshot_state().unwrap();
        write_file(&repo.root().join("a.txt"), b"dirty\n");
        repo.apply_snapshot(&snap).unwrap();
        assert_eq!(std::fs::read(repo.root().join("a.txt")).unwrap(), b"v1\n");
    }

    #[test]
    fn apply_snapshot_preserves_untracked_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"a\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        repo.commit("init\n", &fixed_identity()).unwrap();
        let snap = repo.snapshot_state().unwrap();
        // Add an untracked file *and* dirty the worktree-state via a new file.
        write_file(&repo.root().join("untracked.txt"), b"keep me\n");
        repo.apply_snapshot(&snap).unwrap();
        assert!(repo.root().join("untracked.txt").is_file());
    }

    #[test]
    fn apply_snapshot_keeps_staged_file_after_commit_undo() {
        // Simulates `tz commit` then `tz undo`: the snapshot's HEAD is
        // unborn but its index has the file, so the worktree should
        // still contain it.
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"hi\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        let pre_commit = repo.snapshot_state().unwrap();
        repo.commit("first\n", &fixed_identity()).unwrap();
        repo.apply_snapshot(&pre_commit).unwrap();
        assert_eq!(
            std::fs::read(repo.root().join("a.txt")).unwrap(),
            b"hi\n",
            "the file should remain on disk because it's still in the snapshot's index"
        );
        assert!(repo.refs().read_branch("main").unwrap().is_none());
    }

    #[test]
    fn snapshot_captures_and_restores_merge_head() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"a\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        let oid = repo.commit("init\n", &fixed_identity()).unwrap();
        // Pretend a merge is in progress.
        repo.write_merge_head(oid).unwrap();
        let snap = repo.snapshot_state().unwrap();
        assert_eq!(snap.merge_head, Some(oid));

        // Clear and re-apply: MERGE_HEAD should come back.
        repo.clear_merge_head().unwrap();
        assert_eq!(repo.read_merge_head().unwrap(), None);
        repo.apply_snapshot(&snap).unwrap();
        assert_eq!(repo.read_merge_head().unwrap(), Some(oid));

        // Apply a snapshot with no merge_head: file should go away.
        let mut snap2 = snap.clone();
        snap2.merge_head = None;
        repo.apply_snapshot(&snap2).unwrap();
        assert_eq!(repo.read_merge_head().unwrap(), None);
    }

    #[test]
    fn apply_snapshot_restores_branch_that_was_deleted() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"a\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        repo.commit("init\n", &fixed_identity()).unwrap();
        repo.create_branch("feat", None).unwrap();
        let snap = repo.snapshot_state().unwrap();
        repo.delete_branch("feat", false).unwrap();
        assert!(repo.refs().read_branch("feat").unwrap().is_none());

        let report = repo.apply_snapshot(&snap).unwrap();
        assert_eq!(report.branches_updated, 1);
        assert!(repo.refs().read_branch("feat").unwrap().is_some());
    }

    #[test]
    fn snapshot_captures_and_restores_large_policy() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let before = repo.snapshot_state().unwrap();
        assert!(before.large_policy.is_none(), "no file → snapshot has None");

        let cfg = LargePolicyConfig {
            version: crate::LARGE_POLICY_VERSION,
            large: crate::LargeRules {
                patterns: vec!["*.bin".to_string()],
                min_size_bytes: None,
            },
            sparse: crate::SparseRules {
                patterns: vec!["src/**".to_string()],
            },
        };
        cfg.save(repo.root()).unwrap();
        let after = repo.snapshot_state().unwrap();
        assert_eq!(after.large_policy.as_ref(), Some(&cfg));

        // Apply `before`: file should disappear.
        repo.apply_snapshot(&before).unwrap();
        assert!(!LargePolicyConfig::path_in(repo.root()).is_file());

        // Apply `after`: file should come back.
        repo.apply_snapshot(&after).unwrap();
        let round = LargePolicyConfig::load(repo.root()).unwrap();
        assert_eq!(round, cfg);
    }

    #[test]
    fn snapshot_captures_and_restores_dependencies() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let before = repo.snapshot_state().unwrap();
        assert!(before.dependencies.is_none());
        assert!(before.dependency_lock.is_none());

        let mut manifest = crate::dependencies::DependencyManifest::default();
        manifest.deps.insert(
            "libs/parser".to_string(),
            crate::dependencies::DependencyEntry {
                url: "file:///remote/parser.git".to_string(),
                r#ref: "main".to_string(),
            },
        );
        manifest.save(repo.root()).unwrap();
        let mut lock = crate::dependencies::DependencyLock::default();
        lock.deps.insert(
            "libs/parser".to_string(),
            crate::dependencies::LockedDependency {
                url: "file:///remote/parser.git".to_string(),
                r#ref: "main".to_string(),
                resolved_commit: ObjectId::hash_bytes(b"x"),
            },
        );
        lock.save(repo.root()).unwrap();

        let after = repo.snapshot_state().unwrap();
        assert_eq!(after.dependencies.as_ref(), Some(&manifest));
        assert_eq!(after.dependency_lock.as_ref(), Some(&lock));

        // Apply `before`: both files should disappear.
        repo.apply_snapshot(&before).unwrap();
        assert!(!crate::dependencies::DependencyManifest::path_in(repo.root()).is_file());
        assert!(!crate::dependencies::DependencyLock::path_in(repo.root()).is_file());

        // Apply `after`: both should come back exactly.
        repo.apply_snapshot(&after).unwrap();
        assert_eq!(
            crate::dependencies::DependencyManifest::load(repo.root()).unwrap(),
            manifest
        );
        assert_eq!(
            crate::dependencies::DependencyLock::load(repo.root()).unwrap(),
            lock
        );
    }

    #[test]
    fn snapshot_captures_and_restores_remote_tracking_refs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let oid = ObjectId::hash_bytes(b"r");
        repo.refs()
            .write_remote_branch("origin", "main", oid)
            .unwrap();
        repo.refs()
            .write_remote_branch("origin", "feat", oid)
            .unwrap();
        let snap = repo.snapshot_state().unwrap();
        assert_eq!(snap.remote_branches.get("origin").unwrap().len(), 2);

        // Delete one ref and add an unrelated one; apply should reconcile.
        repo.refs().delete_remote_branch("origin", "feat").unwrap();
        let other = ObjectId::hash_bytes(b"o");
        repo.refs()
            .write_remote_branch("origin", "extra", other)
            .unwrap();
        repo.apply_snapshot(&snap).unwrap();

        let listed: Vec<_> = repo
            .refs()
            .list_remote_branches("origin")
            .unwrap()
            .into_iter()
            .map(|b| b.name)
            .collect();
        assert_eq!(listed, vec!["feat".to_string(), "main".to_string()]);
    }
}
