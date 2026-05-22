//! Ref store — HEAD and branch refs.
//!
//! On-disk layout under `<repo>/.tenzen/`:
//!
//! * `HEAD` — either `"ref: refs/heads/<name>\n"` (symref) or `"<64-hex>\n"`
//!   (detached).
//! * `refs/heads/<name>` — a file containing `"<64-hex>\n"`.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::io_ctx;

/// State of the `HEAD` ref.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HeadState {
    /// `HEAD` points at a branch by name. `target` is the OID the branch
    /// currently resolves to, or `None` if the branch ref file does not
    /// yet exist (i.e. unborn HEAD — typical right after `tz init`).
    Symref {
        /// Branch name (just the short name, e.g. `"main"`).
        branch: String,
        /// Resolved OID if the branch ref exists.
        target: Option<ObjectId>,
    },
    /// `HEAD` is detached at a specific commit OID.
    Detached(ObjectId),
}

const SYMREF_PREFIX: &str = "ref: refs/heads/";

/// An entry returned by [`RefStore::list_branches`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Branch {
    /// Short branch name (`"main"`, `"feat/x"`, ...).
    pub name: String,
    /// The OID the branch resolves to, or `None` if the ref file is
    /// present but malformed (e.g. truncated, non-hex content).
    pub target: Option<ObjectId>,
}

/// Handle to a repository's ref directory tree.
#[derive(Clone, Debug)]
pub struct RefStore {
    tenzen_dir: PathBuf,
}

impl RefStore {
    /// Opens (does not create) the ref store at `<repo_root>/.tenzen`.
    pub fn open(repo_root: &Path) -> Self {
        Self {
            tenzen_dir: repo_root.join(".tenzen"),
        }
    }

    /// Returns the absolute path to the `.tenzen/` directory.
    pub fn tenzen_dir(&self) -> &Path {
        &self.tenzen_dir
    }

    fn head_path(&self) -> PathBuf {
        self.tenzen_dir.join("HEAD")
    }

    fn branch_path(&self, name: &str) -> PathBuf {
        self.tenzen_dir.join("refs").join("heads").join(name)
    }

    fn remote_branch_path(&self, remote: &str, branch: &str) -> PathBuf {
        self.tenzen_dir
            .join("refs")
            .join("remotes")
            .join(remote)
            .join(branch)
    }

    fn remote_dir(&self, remote: &str) -> PathBuf {
        self.tenzen_dir.join("refs").join("remotes").join(remote)
    }

    /// Reads the current `HEAD` state.
    pub fn read_head(&self) -> Result<HeadState, TenzenError> {
        let raw = io_ctx::read_to_string(&self.head_path())?;
        let trimmed = raw.trim_end_matches('\n');
        if let Some(branch) = trimmed.strip_prefix(SYMREF_PREFIX) {
            validate_branch_name(branch)?;
            let target = self.read_branch(branch)?;
            return Ok(HeadState::Symref {
                branch: branch.to_string(),
                target,
            });
        }
        let oid = ObjectId::from_hex(trimmed)?;
        Ok(HeadState::Detached(oid))
    }

    /// Overwrites `HEAD` with a symbolic ref pointing at `<branch>`.
    pub fn write_head_symref(&self, branch: &str) -> Result<(), TenzenError> {
        validate_branch_name(branch)?;
        let contents = format!("{SYMREF_PREFIX}{branch}\n");
        io_ctx::write(&self.head_path(), contents.as_bytes())
    }

    /// Overwrites `HEAD` with a raw OID (detached state).
    pub fn write_head_detached(&self, oid: ObjectId) -> Result<(), TenzenError> {
        let contents = format!("{}\n", oid.to_hex());
        io_ctx::write(&self.head_path(), contents.as_bytes())
    }

    /// Reads a branch ref. Returns `Ok(None)` if the ref file is missing.
    pub fn read_branch(&self, name: &str) -> Result<Option<ObjectId>, TenzenError> {
        validate_branch_name(name)?;
        let path = self.branch_path(name);
        if !io_ctx::try_exists(&path)? {
            return Ok(None);
        }
        let raw = io_ctx::read_to_string(&path)?;
        let trimmed = raw.trim_end_matches('\n');
        Ok(Some(ObjectId::from_hex(trimmed)?))
    }

    /// Writes a branch ref, creating the `refs/heads/` subdirectory tree
    /// if necessary.
    pub fn write_branch(&self, name: &str, oid: ObjectId) -> Result<(), TenzenError> {
        validate_branch_name(name)?;
        let path = self.branch_path(name);
        if let Some(parent) = path.parent() {
            io_ctx::create_dir_all(parent)?;
        }
        let contents = format!("{}\n", oid.to_hex());
        io_ctx::write(&path, contents.as_bytes())
    }

    /// Deletes a branch ref. Returns `Ok(false)` when nothing was there.
    pub fn delete_branch(&self, name: &str) -> Result<bool, TenzenError> {
        validate_branch_name(name)?;
        let path = self.branch_path(name);
        if !io_ctx::try_exists(&path)? {
            return Ok(false);
        }
        std::fs::remove_file(&path).map_err(|source| TenzenError::IoAt {
            path: path.clone(),
            source,
        })?;
        Ok(true)
    }

    /// Returns true iff a branch ref with this name exists.
    pub fn branch_exists(&self, name: &str) -> Result<bool, TenzenError> {
        validate_branch_name(name)?;
        io_ctx::try_exists(&self.branch_path(name))
    }

    /// Lists every branch under `refs/heads/`, recursing into nested
    /// directories (so `refs/heads/feat/x` shows up as branch `"feat/x"`).
    /// Entries with malformed contents are still listed, but with
    /// [`Branch::target`] set to `None`.
    ///
    /// The result is sorted by name. An empty repository yields `[]`.
    pub fn list_branches(&self) -> Result<Vec<Branch>, TenzenError> {
        let heads = self.tenzen_dir.join("refs").join("heads");
        if !io_ctx::try_exists(&heads)? {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        collect_branches(&heads, "", &mut out)?;
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Reads a remote-tracking branch ref. Returns `Ok(None)` if the ref
    /// file is missing.
    pub fn read_remote_branch(
        &self,
        remote: &str,
        branch: &str,
    ) -> Result<Option<ObjectId>, TenzenError> {
        validate_remote_name(remote)?;
        validate_branch_name(branch)?;
        let path = self.remote_branch_path(remote, branch);
        if !io_ctx::try_exists(&path)? {
            return Ok(None);
        }
        let raw = io_ctx::read_to_string(&path)?;
        let trimmed = raw.trim_end_matches('\n');
        Ok(Some(ObjectId::from_hex(trimmed)?))
    }

    /// Writes a remote-tracking branch ref, creating the
    /// `refs/remotes/<remote>/` subdirectory tree if necessary.
    pub fn write_remote_branch(
        &self,
        remote: &str,
        branch: &str,
        oid: ObjectId,
    ) -> Result<(), TenzenError> {
        validate_remote_name(remote)?;
        validate_branch_name(branch)?;
        let path = self.remote_branch_path(remote, branch);
        if let Some(parent) = path.parent() {
            io_ctx::create_dir_all(parent)?;
        }
        let contents = format!("{}\n", oid.to_hex());
        io_ctx::write(&path, contents.as_bytes())
    }

    /// Deletes a remote-tracking branch ref. Returns `Ok(false)` when
    /// nothing was there.
    pub fn delete_remote_branch(&self, remote: &str, branch: &str) -> Result<bool, TenzenError> {
        validate_remote_name(remote)?;
        validate_branch_name(branch)?;
        let path = self.remote_branch_path(remote, branch);
        if !io_ctx::try_exists(&path)? {
            return Ok(false);
        }
        std::fs::remove_file(&path).map_err(|source| TenzenError::IoAt {
            path: path.clone(),
            source,
        })?;
        Ok(true)
    }

    /// Lists every remote-tracking branch under `refs/remotes/<remote>/`,
    /// recursing into nested directories. The result is sorted by name.
    pub fn list_remote_branches(&self, remote: &str) -> Result<Vec<Branch>, TenzenError> {
        validate_remote_name(remote)?;
        let dir = self.remote_dir(remote);
        if !io_ctx::try_exists(&dir)? {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        collect_branches(&dir, "", &mut out)?;
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Lists every configured remote name (i.e. immediate
    /// subdirectories of `refs/remotes/`). The result is sorted.
    pub fn list_remotes(&self) -> Result<Vec<String>, TenzenError> {
        let remotes_dir = self.tenzen_dir.join("refs").join("remotes");
        if !io_ctx::try_exists(&remotes_dir)? {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in io_ctx::read_dir(&remotes_dir)? {
            let entry = entry.map_err(|source| TenzenError::IoAt {
                path: remotes_dir.clone(),
                source,
            })?;
            let meta = io_ctx::symlink_metadata(&entry.path())?;
            if !meta.file_type().is_dir() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str() {
                out.push(name.to_string());
            }
        }
        out.sort();
        Ok(out)
    }
}

fn collect_branches(dir: &Path, prefix: &str, out: &mut Vec<Branch>) -> Result<(), TenzenError> {
    for entry in io_ctx::read_dir(dir)? {
        let entry = entry.map_err(|source| TenzenError::IoAt {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = match name.to_str() {
            Some(s) => s.to_string(),
            None => continue,
        };
        let meta = io_ctx::symlink_metadata(&path)?;
        let file_type = meta.file_type();
        let full_name = if prefix.is_empty() {
            name_str
        } else {
            format!("{prefix}/{name_str}")
        };
        if file_type.is_dir() {
            collect_branches(&path, &full_name, out)?;
        } else if file_type.is_file() {
            let target = match io_ctx::read_to_string(&path) {
                Ok(raw) => {
                    let trimmed = raw.trim_end_matches('\n');
                    ObjectId::from_hex(trimmed).ok()
                }
                Err(_) => None,
            };
            out.push(Branch {
                name: full_name,
                target,
            });
        }
    }
    Ok(())
}

/// Rejects remote names that contain anything other than a flat ASCII
/// identifier. Phase 5 keeps the rules tight: no `/` (because it would
/// collide with the `<remote>/<branch>` directory layout), no leading
/// hyphen or dot, no whitespace. Branch names themselves can still nest
/// via `/`, but the remote prefix is one path component.
fn validate_remote_name(name: &str) -> Result<(), TenzenError> {
    if name.is_empty() {
        return Err(TenzenError::InvalidObject {
            context: "remote name".to_string(),
            reason: "remote name is empty".to_string(),
        });
    }
    if name.starts_with('-') || name.starts_with('.') {
        return Err(TenzenError::InvalidObject {
            context: "remote name".to_string(),
            reason: format!("remote name {name:?} starts with a reserved character"),
        });
    }
    for ch in name.chars() {
        let allowed = ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.');
        if !allowed {
            return Err(TenzenError::InvalidObject {
                context: "remote name".to_string(),
                reason: format!("remote name {name:?} contains invalid character {ch:?}"),
            });
        }
    }
    Ok(())
}

/// Rejects branch names that would be ambiguous, dangerous, or unsupported
/// in Phase 1. The allowed alphabet is a deliberate subset of Git's: ASCII
/// letters/digits, `_`, `-`, `.`, plus `/` for nested branches (`feat/x`),
/// with no `..`, no leading dot, no `@{`, no spaces, no control chars.
fn validate_branch_name(name: &str) -> Result<(), TenzenError> {
    if name.is_empty() {
        return Err(TenzenError::InvalidObject {
            context: "branch name".to_string(),
            reason: "branch name is empty".to_string(),
        });
    }
    if name.contains("..") || name.contains("@{") {
        return Err(TenzenError::InvalidObject {
            context: "branch name".to_string(),
            reason: format!("branch name {name:?} contains forbidden sequence"),
        });
    }
    if name.starts_with('-') || name.starts_with('.') || name.starts_with('/') {
        return Err(TenzenError::InvalidObject {
            context: "branch name".to_string(),
            reason: format!("branch name {name:?} starts with a reserved character"),
        });
    }
    for ch in name.chars() {
        let allowed = ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/');
        if !allowed {
            return Err(TenzenError::InvalidObject {
                context: "branch name".to_string(),
                reason: format!("branch name {name:?} contains invalid character {ch:?}"),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, RefStore) {
        let tmp = tempfile::TempDir::new().unwrap();
        let tenzen_dir = tmp.path().join(".tenzen");
        std::fs::create_dir_all(tenzen_dir.join("refs").join("heads")).unwrap();
        let store = RefStore::open(tmp.path());
        (tmp, store)
    }

    #[test]
    fn write_then_read_symref_head() {
        let (_tmp, store) = setup();
        store.write_head_symref("main").unwrap();
        let head = store.read_head().unwrap();
        match head {
            HeadState::Symref { branch, target } => {
                assert_eq!(branch, "main");
                assert!(target.is_none(), "unborn branch should resolve to None");
            }
            HeadState::Detached(_) => panic!("expected symref HEAD"),
        }
    }

    #[test]
    fn write_then_read_detached_head() {
        let (_tmp, store) = setup();
        let oid = ObjectId::hash_bytes(b"x");
        store.write_head_detached(oid).unwrap();
        let head = store.read_head().unwrap();
        assert_eq!(head, HeadState::Detached(oid));
    }

    #[test]
    fn branch_round_trip() {
        let (_tmp, store) = setup();
        let oid = ObjectId::hash_bytes(b"commit");
        store.write_branch("main", oid).unwrap();
        let read = store.read_branch("main").unwrap();
        assert_eq!(read, Some(oid));
    }

    #[test]
    fn read_missing_branch_returns_none() {
        let (_tmp, store) = setup();
        let read = store.read_branch("does-not-exist").unwrap();
        assert!(read.is_none());
    }

    #[test]
    fn symref_head_resolves_branch_target() {
        let (_tmp, store) = setup();
        let oid = ObjectId::hash_bytes(b"commit");
        store.write_head_symref("main").unwrap();
        store.write_branch("main", oid).unwrap();
        let head = store.read_head().unwrap();
        assert_eq!(
            head,
            HeadState::Symref {
                branch: "main".to_string(),
                target: Some(oid),
            }
        );
    }

    #[test]
    fn invalid_branch_name_is_rejected() {
        let (_tmp, store) = setup();
        assert!(store.write_head_symref("").is_err());
        assert!(store.write_head_symref(".hidden").is_err());
        assert!(store.write_head_symref("has space").is_err());
        assert!(store.write_head_symref("foo..bar").is_err());
    }

    #[test]
    fn list_branches_empty_returns_empty() {
        let (_tmp, store) = setup();
        let branches = store.list_branches().unwrap();
        assert!(branches.is_empty());
    }

    #[test]
    fn list_branches_returns_sorted_by_name() {
        let (_tmp, store) = setup();
        store
            .write_branch("zeta", ObjectId::hash_bytes(b"z"))
            .unwrap();
        store
            .write_branch("alpha", ObjectId::hash_bytes(b"a"))
            .unwrap();
        store
            .write_branch("middle", ObjectId::hash_bytes(b"m"))
            .unwrap();
        let names: Vec<_> = store
            .list_branches()
            .unwrap()
            .into_iter()
            .map(|b| b.name)
            .collect();
        assert_eq!(names, vec!["alpha", "middle", "zeta"]);
    }

    #[test]
    fn list_branches_recurses_nested_directories() {
        let (_tmp, store) = setup();
        store
            .write_branch("feat/x", ObjectId::hash_bytes(b"x"))
            .unwrap();
        store
            .write_branch("feat/y", ObjectId::hash_bytes(b"y"))
            .unwrap();
        let names: Vec<_> = store
            .list_branches()
            .unwrap()
            .into_iter()
            .map(|b| b.name)
            .collect();
        assert_eq!(names, vec!["feat/x", "feat/y"]);
    }

    #[test]
    fn list_branches_with_malformed_ref_yields_none_target() {
        let (_tmp, store) = setup();
        let bad = store.tenzen_dir.join("refs").join("heads").join("bad");
        std::fs::write(&bad, b"not-hex\n").unwrap();
        let branches = store.list_branches().unwrap();
        assert_eq!(branches.len(), 1);
        assert_eq!(branches[0].name, "bad");
        assert!(branches[0].target.is_none());
    }

    #[test]
    fn delete_branch_removes_existing_ref() {
        let (_tmp, store) = setup();
        store
            .write_branch("victim", ObjectId::hash_bytes(b"v"))
            .unwrap();
        assert!(store.branch_exists("victim").unwrap());
        let deleted = store.delete_branch("victim").unwrap();
        assert!(deleted);
        assert!(!store.branch_exists("victim").unwrap());
    }

    #[test]
    fn delete_branch_returns_false_when_absent() {
        let (_tmp, store) = setup();
        let deleted = store.delete_branch("ghost").unwrap();
        assert!(!deleted);
    }

    #[test]
    fn remote_branch_round_trip() {
        let (_tmp, store) = setup();
        let oid = ObjectId::hash_bytes(b"commit");
        store.write_remote_branch("origin", "main", oid).unwrap();
        let read = store.read_remote_branch("origin", "main").unwrap();
        assert_eq!(read, Some(oid));
    }

    #[test]
    fn read_missing_remote_branch_returns_none() {
        let (_tmp, store) = setup();
        let read = store.read_remote_branch("origin", "main").unwrap();
        assert!(read.is_none());
    }

    #[test]
    fn list_remote_branches_recurses() {
        let (_tmp, store) = setup();
        store
            .write_remote_branch("origin", "feat/x", ObjectId::hash_bytes(b"x"))
            .unwrap();
        store
            .write_remote_branch("origin", "main", ObjectId::hash_bytes(b"m"))
            .unwrap();
        let names: Vec<_> = store
            .list_remote_branches("origin")
            .unwrap()
            .into_iter()
            .map(|b| b.name)
            .collect();
        assert_eq!(names, vec!["feat/x", "main"]);
    }

    #[test]
    fn list_remotes_returns_sorted_directory_names() {
        let (_tmp, store) = setup();
        store
            .write_remote_branch("zeta", "main", ObjectId::hash_bytes(b"z"))
            .unwrap();
        store
            .write_remote_branch("alpha", "main", ObjectId::hash_bytes(b"a"))
            .unwrap();
        let remotes = store.list_remotes().unwrap();
        assert_eq!(remotes, vec!["alpha".to_string(), "zeta".to_string()]);
    }

    #[test]
    fn delete_remote_branch_removes_ref() {
        let (_tmp, store) = setup();
        store
            .write_remote_branch("origin", "victim", ObjectId::hash_bytes(b"v"))
            .unwrap();
        assert!(store.delete_remote_branch("origin", "victim").unwrap());
        assert!(store
            .read_remote_branch("origin", "victim")
            .unwrap()
            .is_none());
    }

    #[test]
    fn invalid_remote_name_is_rejected() {
        let (_tmp, store) = setup();
        assert!(store
            .write_remote_branch("", "main", ObjectId::hash_bytes(b"x"))
            .is_err());
        assert!(store
            .write_remote_branch("a/b", "main", ObjectId::hash_bytes(b"x"))
            .is_err());
        assert!(store
            .write_remote_branch("-bad", "main", ObjectId::hash_bytes(b"x"))
            .is_err());
        assert!(store
            .write_remote_branch(".hidden", "main", ObjectId::hash_bytes(b"x"))
            .is_err());
    }
}
