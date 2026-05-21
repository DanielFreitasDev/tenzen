//! Ref store — HEAD and branch refs.
//!
//! On-disk layout under `<repo>/.tenzen/`:
//!
//! * `HEAD` — either `"ref: refs/heads/<name>\n"` (symref) or `"<64-hex>\n"`
//!   (detached).
//! * `refs/heads/<name>` — a file containing `"<64-hex>\n"`.

use std::path::{Path, PathBuf};

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::io_ctx;

/// State of the `HEAD` ref.
#[derive(Clone, Debug, PartialEq, Eq)]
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
}
