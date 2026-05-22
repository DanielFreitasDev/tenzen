//! Tree- and worktree-level diff analysis.
//!
//! The functions here return *structural* descriptions of changes — what
//! paths were added/removed/modified, with the OIDs and modes on each
//! side. Rendering the actual line-level diff (with hunks) lives in the
//! `tenzen-diff` crate.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::index::Index;
use crate::io_ctx;
use crate::object::{Blob, Object, TreeEntryMode};
use crate::refs::HeadState;
use crate::repo::Repository;

/// Classification of a per-path change between two trees (or between
/// tree and index, or between index and working tree).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeChangeKind {
    /// The path is present on the new side only.
    Added,
    /// The path exists on both sides but the blob OID differs.
    Modified,
    /// The path is present on the old side only.
    Deleted,
    /// Same blob, different file mode (e.g. `File` → `Executable`).
    ModeChange,
}

/// A single per-path change between two object-store trees (or between
/// HEAD's tree and the staged index).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TreeChange {
    /// Repository-relative path.
    pub path: String,
    /// Kind of change.
    pub kind: TreeChangeKind,
    /// OID on the old side, or `None` when the path is being added.
    pub old_oid: Option<ObjectId>,
    /// OID on the new side, or `None` when the path is being removed.
    pub new_oid: Option<ObjectId>,
    /// File mode on the old side.
    pub old_mode: Option<TreeEntryMode>,
    /// File mode on the new side.
    pub new_mode: Option<TreeEntryMode>,
}

/// A single per-path change between the index and the working tree.
///
/// Unlike [`TreeChange`], the new side carries raw bytes — the working
/// tree has no OIDs until you hash its content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorktreeChange {
    /// Repository-relative path.
    pub path: String,
    /// Kind of change.
    pub kind: TreeChangeKind,
    /// OID staged in the index, or `None` when the file is untracked.
    pub index_oid: Option<ObjectId>,
    /// Working-tree bytes, or `None` when the file is gone from disk.
    /// Skipped on serialization — JSON output of a diff carries OIDs,
    /// not byte payloads.
    #[serde(skip)]
    pub working_bytes: Option<Vec<u8>>,
    /// Index-side file mode.
    pub index_mode: Option<TreeEntryMode>,
}

impl Repository {
    /// Diffs two trees identified by their root commit OIDs.
    ///
    /// `None` on either side means "empty tree" (useful for showing the
    /// initial commit as "everything added").
    pub fn diff_trees(
        &self,
        base: Option<ObjectId>,
        target: Option<ObjectId>,
    ) -> Result<Vec<TreeChange>, TenzenError> {
        let base_map = self.head_tree_entries(base)?;
        let target_map = self.head_tree_entries(target)?;
        Ok(diff_path_maps(&base_map, &target_map))
    }

    /// Diff between HEAD's tree and the index (i.e. "what is staged").
    pub fn diff_staged(&self) -> Result<Vec<TreeChange>, TenzenError> {
        let head_oid = match self.refs().read_head()? {
            HeadState::Symref { target, .. } => target,
            HeadState::Detached(oid) => Some(oid),
        };
        let head_map = self.head_tree_entries(head_oid)?;
        let index = Index::load(self.root())?;
        let index_map: BTreeMap<String, (TreeEntryMode, ObjectId)> = index
            .entries
            .iter()
            .map(|e| (e.path.clone(), (e.mode, e.oid)))
            .collect();
        Ok(diff_path_maps(&head_map, &index_map))
    }

    /// Diff between the index and the working tree (i.e. "what is
    /// modified but not yet staged"). Returns deletions when the file
    /// is missing from disk.
    pub fn diff_unstaged(&self) -> Result<Vec<WorktreeChange>, TenzenError> {
        let index = Index::load(self.root())?;
        let mut out = Vec::new();
        for entry in &index.entries {
            let absolute = repo_absolute(self.root(), &entry.path);
            let working = match io_ctx::read(&absolute) {
                Ok(bytes) => Some(bytes),
                Err(TenzenError::IoAt { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    None
                }
                Err(other) => return Err(other),
            };
            match &working {
                None => out.push(WorktreeChange {
                    path: entry.path.clone(),
                    kind: TreeChangeKind::Deleted,
                    index_oid: Some(entry.oid),
                    working_bytes: None,
                    index_mode: Some(entry.mode),
                }),
                Some(bytes) => {
                    let working_oid = Object::Blob(Blob::new(bytes.clone())).oid();
                    if working_oid != entry.oid {
                        out.push(WorktreeChange {
                            path: entry.path.clone(),
                            kind: TreeChangeKind::Modified,
                            index_oid: Some(entry.oid),
                            working_bytes: working.clone(),
                            index_mode: Some(entry.mode),
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }
}

fn repo_absolute(root: &std::path::Path, rel: &str) -> std::path::PathBuf {
    let mut buf = root.to_path_buf();
    for segment in rel.split('/') {
        buf.push(segment);
    }
    buf
}

fn diff_path_maps(
    old: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
    new: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
) -> Vec<TreeChange> {
    let mut out = Vec::new();
    let all_paths: std::collections::BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for path in all_paths {
        match (old.get(path), new.get(path)) {
            (None, None) => {}
            (None, Some((mode, oid))) => out.push(TreeChange {
                path: path.clone(),
                kind: TreeChangeKind::Added,
                old_oid: None,
                new_oid: Some(*oid),
                old_mode: None,
                new_mode: Some(*mode),
            }),
            (Some((mode, oid)), None) => out.push(TreeChange {
                path: path.clone(),
                kind: TreeChangeKind::Deleted,
                old_oid: Some(*oid),
                new_oid: None,
                old_mode: Some(*mode),
                new_mode: None,
            }),
            (Some((old_mode, old_oid)), Some((new_mode, new_oid))) => {
                if old_oid != new_oid {
                    out.push(TreeChange {
                        path: path.clone(),
                        kind: TreeChangeKind::Modified,
                        old_oid: Some(*old_oid),
                        new_oid: Some(*new_oid),
                        old_mode: Some(*old_mode),
                        new_mode: Some(*new_mode),
                    });
                } else if old_mode != new_mode {
                    out.push(TreeChange {
                        path: path.clone(),
                        kind: TreeChangeKind::ModeChange,
                        old_oid: Some(*old_oid),
                        new_oid: Some(*new_oid),
                        old_mode: Some(*old_mode),
                        new_mode: Some(*new_mode),
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Identity;
    use std::path::Path;

    fn write_file(path: &Path, body: &[u8]) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(path, body).unwrap();
    }

    fn fixed_identity() -> Identity {
        Identity::with_time(
            "Alice".to_string(),
            "alice@example.com".to_string(),
            1_700_000_000,
        )
    }

    fn commit_one(repo: &Repository, path: &str, body: &[u8], msg: &str) -> ObjectId {
        write_file(&repo.root().join(path), body);
        repo.stage(&[repo.root().join(path).as_path()]).unwrap();
        repo.commit(msg, &fixed_identity()).unwrap()
    }

    #[test]
    fn diff_trees_detects_addition() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let head = commit_one(&repo, "a.txt", b"a\n", "init\n");
        let changes = repo.diff_trees(None, Some(head)).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, TreeChangeKind::Added);
        assert_eq!(changes[0].path, "a.txt");
    }

    #[test]
    fn diff_trees_detects_deletion() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let head = commit_one(&repo, "a.txt", b"a\n", "init\n");
        let changes = repo.diff_trees(Some(head), None).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, TreeChangeKind::Deleted);
    }

    #[test]
    fn diff_trees_detects_modification() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let first = commit_one(&repo, "a.txt", b"v1\n", "first\n");
        write_file(&repo.root().join("a.txt"), b"v2\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        let second = repo.commit("second\n", &fixed_identity()).unwrap();
        let changes = repo.diff_trees(Some(first), Some(second)).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, TreeChangeKind::Modified);
    }

    #[test]
    fn diff_trees_none_none_returns_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let changes = repo.diff_trees(None, None).unwrap();
        assert!(changes.is_empty());
    }

    #[test]
    fn diff_staged_in_clean_repo_returns_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        let changes = repo.diff_staged().unwrap();
        assert!(changes.is_empty());
    }

    #[test]
    fn diff_staged_detects_newly_staged_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        write_file(&repo.root().join("b.txt"), b"b\n");
        repo.stage(&[repo.root().join("b.txt").as_path()]).unwrap();
        let changes = repo.diff_staged().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, TreeChangeKind::Added);
        assert_eq!(changes[0].path, "b.txt");
    }

    #[test]
    fn diff_unstaged_detects_modified_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"v1\n", "init\n");
        write_file(&repo.root().join("a.txt"), b"v2\n");
        let changes = repo.diff_unstaged().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, TreeChangeKind::Modified);
        assert_eq!(changes[0].path, "a.txt");
        assert_eq!(changes[0].working_bytes.as_deref(), Some(b"v2\n".as_ref()));
    }

    #[test]
    fn diff_unstaged_detects_deleted_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"v1\n", "init\n");
        std::fs::remove_file(repo.root().join("a.txt")).unwrap();
        let changes = repo.diff_unstaged().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, TreeChangeKind::Deleted);
        assert!(changes[0].working_bytes.is_none());
    }

    #[test]
    fn diff_unstaged_clean_repo_returns_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        let changes = repo.diff_unstaged().unwrap();
        assert!(changes.is_empty());
    }
}
