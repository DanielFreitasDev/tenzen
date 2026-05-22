//! On-disk operation log: append-only JSONL plus a tiny state sidecar.
//!
//! Layout under `<repo>/.tenzen/oplog/`:
//!
//! * `log.jsonl` — one [`OpEntry`] per line, never rewritten.
//! * `state.json` — `{ "active": [OpId, ...], "redo_queue": [OpId, ...] }`.
//!   `active` is the chronological sequence of "live" mutations (i.e.
//!   mutations whose effect is currently observable). `redo_queue` is
//!   the LIFO stack of mutations that have been undone but can still be
//!   re-applied.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tenzen_core::{Identity, RefSnapshot, Repository, TenzenError};

use crate::op::{IdentitySnapshot, OpEntry, OpId, OpKind};

/// On-disk navigation state of the oplog.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct OplogState {
    /// Chronologically-ordered list of `op_id`s that are "currently
    /// active" mutations. After any new mutation the new id is pushed
    /// on the end.
    #[serde(default)]
    active: Vec<OpId>,
    /// LIFO stack of mutation `op_id`s that have been undone but can
    /// still be redone. Any new mutation clears this.
    #[serde(default)]
    redo_queue: Vec<OpId>,
}

/// Handle to the operation log of a single Tenzen repository.
pub struct Oplog {
    log_path: PathBuf,
    state_path: PathBuf,
    state: OplogState,
}

/// Outcome of [`Oplog::undo`].
#[derive(Clone, Debug, Serialize)]
pub struct UndoReport {
    /// `op_id` of the entry that was undone.
    pub undone: OpId,
    /// `op_id` of the new `Undo` entry recorded.
    pub recorded: OpId,
    /// Short summary of the entry that was undone, for printing.
    pub description: String,
}

/// Outcome of [`Oplog::redo`].
#[derive(Clone, Debug, Serialize)]
pub struct RedoReport {
    /// `op_id` of the entry that was re-applied.
    pub redone: OpId,
    /// `op_id` of the new `Redo` entry recorded.
    pub recorded: OpId,
    /// Short summary of the entry that was redone.
    pub description: String,
}

/// Outcome of [`Oplog::restore`].
#[derive(Clone, Debug, Serialize)]
pub struct RestoreReport {
    /// `op_id` the caller requested.
    pub target: OpId,
    /// `op_id` of the new `Restore` entry recorded.
    pub recorded: OpId,
    /// Short summary of the entry that was restored.
    pub description: String,
}

impl Oplog {
    /// Opens (or creates) the oplog under `<repo>/.tenzen/oplog/`.
    ///
    /// A missing directory or sidecar yields a fresh, empty log.
    pub fn open(repo: &Repository) -> Result<Self, TenzenError> {
        let dir = repo.tenzen_dir().join("oplog");
        fs::create_dir_all(&dir).map_err(|source| TenzenError::IoAt {
            path: dir.clone(),
            source,
        })?;
        let log_path = dir.join("log.jsonl");
        let state_path = dir.join("state.json");
        let state = load_state(&state_path)?;
        Ok(Self {
            log_path,
            state_path,
            state,
        })
    }

    /// Returns true iff the log file has no entries.
    pub fn is_empty(&self) -> Result<bool, TenzenError> {
        if !self.log_path.exists() {
            return Ok(true);
        }
        let meta = fs::metadata(&self.log_path).map_err(|source| TenzenError::IoAt {
            path: self.log_path.clone(),
            source,
        })?;
        Ok(meta.len() == 0)
    }

    /// Reads every entry from the log in chronological order.
    pub fn list(&self) -> Result<Vec<OpEntry>, TenzenError> {
        if !self.log_path.exists() {
            return Ok(Vec::new());
        }
        let text = fs::read_to_string(&self.log_path).map_err(|source| TenzenError::IoAt {
            path: self.log_path.clone(),
            source,
        })?;
        let mut entries = Vec::new();
        for (lineno, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let entry: OpEntry =
                serde_json::from_str(line).map_err(|e| TenzenError::OplogCorrupted {
                    reason: format!("log.jsonl line {}: {}", lineno + 1, e),
                })?;
            entries.push(entry);
        }
        Ok(entries)
    }

    /// Looks up a single entry by id.
    pub fn get(&self, op_id: &OpId) -> Result<Option<OpEntry>, TenzenError> {
        Ok(self.list()?.into_iter().find(|e| e.op_id == *op_id))
    }

    /// `op_id`s currently in the "active" sequence (cloned snapshot).
    pub fn active(&self) -> &[OpId] {
        &self.state.active
    }

    /// `op_id`s currently in the redo queue (top of stack last).
    pub fn redo_queue(&self) -> &[OpId] {
        &self.state.redo_queue
    }

    /// Records a new operation, appending it to `log.jsonl` and
    /// updating the navigation state. Returns the newly-assigned id.
    pub fn record(
        &mut self,
        kind: OpKind,
        description: String,
        identity: Option<&Identity>,
        before: RefSnapshot,
        after: RefSnapshot,
    ) -> Result<OpId, TenzenError> {
        let op_id = self.next_op_id()?;
        let is_mutation = kind.is_mutation();
        let entry = OpEntry {
            op_id: op_id.clone(),
            timestamp_unix: now_unix_seconds(),
            kind,
            description,
            identity: identity.map(IdentitySnapshot::from),
            before,
            after,
        };
        self.append_entry(&entry)?;

        // Update navigation state. Mutations push onto `active` and
        // clear the redo queue; Undo/Redo/Restore manipulate the
        // queues in `undo` / `redo` / `restore` themselves.
        if is_mutation {
            self.state.active.push(op_id.clone());
            self.state.redo_queue.clear();
            self.save_state()?;
        }
        Ok(op_id)
    }

    /// Undoes the most recent active mutation. Reverts repo state to
    /// that mutation's `before` snapshot and appends an [`OpKind::Undo`]
    /// entry. Returns [`TenzenError::NothingToUndo`] when the active
    /// sequence is empty.
    pub fn undo(&mut self, repo: &Repository) -> Result<UndoReport, TenzenError> {
        let target_id = self
            .state
            .active
            .last()
            .cloned()
            .ok_or(TenzenError::NothingToUndo)?;
        let target = self
            .get(&target_id)?
            .ok_or_else(|| TenzenError::OplogCorrupted {
                reason: format!("active set references missing entry {target_id}"),
            })?;

        repo.apply_snapshot(&target.before)?;

        let description = format!("undid {}: {}", target.op_id, target.description);
        let op_id = self.next_op_id()?;
        let entry = OpEntry {
            op_id: op_id.clone(),
            timestamp_unix: now_unix_seconds(),
            kind: OpKind::Undo {
                target: target_id.clone(),
            },
            description,
            identity: target.identity.clone(),
            before: target.after.clone(),
            after: target.before.clone(),
        };
        self.append_entry(&entry)?;

        // active loses its tail; redo_queue gains it.
        self.state.active.pop();
        self.state.redo_queue.push(target_id.clone());
        self.save_state()?;

        Ok(UndoReport {
            undone: target_id,
            recorded: op_id,
            description: target.description,
        })
    }

    /// Re-applies the most recently undone mutation. Returns
    /// [`TenzenError::NothingToRedo`] when there is no eligible entry.
    pub fn redo(&mut self, repo: &Repository) -> Result<RedoReport, TenzenError> {
        let target_id = self
            .state
            .redo_queue
            .last()
            .cloned()
            .ok_or(TenzenError::NothingToRedo)?;
        let target = self
            .get(&target_id)?
            .ok_or_else(|| TenzenError::OplogCorrupted {
                reason: format!("redo queue references missing entry {target_id}"),
            })?;

        repo.apply_snapshot(&target.after)?;

        let description = format!("redid {}: {}", target.op_id, target.description);
        let op_id = self.next_op_id()?;
        let entry = OpEntry {
            op_id: op_id.clone(),
            timestamp_unix: now_unix_seconds(),
            kind: OpKind::Redo {
                target: target_id.clone(),
            },
            description,
            identity: target.identity.clone(),
            before: target.before.clone(),
            after: target.after.clone(),
        };
        self.append_entry(&entry)?;

        self.state.redo_queue.pop();
        self.state.active.push(target_id.clone());
        self.save_state()?;

        Ok(RedoReport {
            redone: target_id,
            recorded: op_id,
            description: target.description,
        })
    }

    /// Restores the repository to the after-state of the entry with
    /// `op_id`. Appends a [`OpKind::Restore`] entry, replaces the
    /// active sequence with `[op_id]`, and clears the redo queue.
    pub fn restore(
        &mut self,
        repo: &Repository,
        op_id: &OpId,
    ) -> Result<RestoreReport, TenzenError> {
        let target = self.get(op_id)?.ok_or_else(|| TenzenError::OpIdNotFound {
            op_id: op_id.to_string(),
        })?;

        let before = repo.snapshot_state()?;
        repo.apply_snapshot(&target.after)?;

        let description = format!("restored to {}: {}", target.op_id, target.description);
        let new_id = self.next_op_id()?;
        let entry = OpEntry {
            op_id: new_id.clone(),
            timestamp_unix: now_unix_seconds(),
            kind: OpKind::Restore {
                target: op_id.clone(),
            },
            description,
            identity: target.identity.clone(),
            before,
            after: target.after.clone(),
        };
        self.append_entry(&entry)?;

        // After a restore the only "active" mutation is the entry we
        // jumped to; the redo queue is meaningless.
        self.state.active.clear();
        if target.kind.is_mutation() {
            self.state.active.push(op_id.clone());
        }
        self.state.redo_queue.clear();
        self.save_state()?;

        Ok(RestoreReport {
            target: op_id.clone(),
            recorded: new_id,
            description: target.description,
        })
    }

    fn next_op_id(&self) -> Result<OpId, TenzenError> {
        let count = self.entry_count()?;
        Ok(OpId::from_sequence(count + 1))
    }

    fn entry_count(&self) -> Result<u64, TenzenError> {
        if !self.log_path.exists() {
            return Ok(0);
        }
        let text = fs::read_to_string(&self.log_path).map_err(|source| TenzenError::IoAt {
            path: self.log_path.clone(),
            source,
        })?;
        Ok(text.lines().filter(|l| !l.trim().is_empty()).count() as u64)
    }

    fn append_entry(&self, entry: &OpEntry) -> Result<(), TenzenError> {
        let mut line = serde_json::to_string(entry).map_err(|e| TenzenError::OplogCorrupted {
            reason: format!("serialise entry: {e}"),
        })?;
        line.push('\n');
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
            .map_err(|source| TenzenError::IoAt {
                path: self.log_path.clone(),
                source,
            })?;
        file.write_all(line.as_bytes())
            .map_err(|source| TenzenError::IoAt {
                path: self.log_path.clone(),
                source,
            })
    }

    fn save_state(&self) -> Result<(), TenzenError> {
        let bytes =
            serde_json::to_vec_pretty(&self.state).map_err(|e| TenzenError::OplogCorrupted {
                reason: format!("serialise state: {e}"),
            })?;
        fs::write(&self.state_path, bytes).map_err(|source| TenzenError::IoAt {
            path: self.state_path.clone(),
            source,
        })
    }
}

fn load_state(path: &std::path::Path) -> Result<OplogState, TenzenError> {
    if !path.exists() {
        return Ok(OplogState::default());
    }
    let bytes = fs::read(path).map_err(|source| TenzenError::IoAt {
        path: path.to_path_buf(),
        source,
    })?;
    if bytes.is_empty() {
        return Ok(OplogState::default());
    }
    serde_json::from_slice(&bytes).map_err(|e| TenzenError::OplogCorrupted {
        reason: format!("state.json: {e}"),
    })
}

fn now_unix_seconds() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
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
    use tenzen_core::Identity;

    fn fixed_identity() -> Identity {
        Identity::with_time(
            "Alice".to_string(),
            "alice@example.com".to_string(),
            1_700_000_000,
        )
    }

    fn write_file(path: &std::path::Path, body: &[u8]) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(path, body).unwrap();
    }

    fn one_commit(repo: &Repository, path: &str, body: &[u8], msg: &str) {
        write_file(&repo.root().join(path), body);
        repo.stage(&[repo.root().join(path).as_path()]).unwrap();
        repo.commit(msg, &fixed_identity()).unwrap();
    }

    #[test]
    fn record_appends_to_log_and_active() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let mut oplog = Oplog::open(&repo).unwrap();
        let before = repo.snapshot_state().unwrap();
        write_file(&repo.root().join("a.txt"), b"a\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        let after = repo.snapshot_state().unwrap();
        let id = oplog
            .record(
                OpKind::Stage {
                    paths: vec!["a.txt".into()],
                },
                "staged a.txt".into(),
                Some(&fixed_identity()),
                before,
                after,
            )
            .unwrap();
        assert_eq!(id.as_str(), "op-1");
        assert_eq!(oplog.active(), std::slice::from_ref(&id));
        assert_eq!(oplog.list().unwrap().len(), 1);
    }

    #[test]
    fn undo_reverts_and_pushes_redo_queue() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let mut oplog = Oplog::open(&repo).unwrap();
        let before = repo.snapshot_state().unwrap();
        one_commit(&repo, "a.txt", b"a\n", "first\n");
        let after = repo.snapshot_state().unwrap();
        let commit_id = oplog
            .record(
                OpKind::Commit {
                    oid: after
                        .branches
                        .get("main")
                        .copied()
                        .expect("main branch exists"),
                    message: "first".into(),
                },
                "first".into(),
                Some(&fixed_identity()),
                before,
                after,
            )
            .unwrap();

        let report = oplog.undo(&repo).unwrap();
        assert_eq!(report.undone, commit_id);
        assert_eq!(oplog.active(), &[] as &[OpId]);
        assert_eq!(oplog.redo_queue(), std::slice::from_ref(&commit_id));
        // a.txt is back in the worktree but unstaged after undo:
        // actually, undo restores both refs AND index. So the index is
        // back to what it was before the commit — meaning a.txt IS still
        // staged. Let's just verify the branch ref is gone.
        assert!(repo.refs().read_branch("main").unwrap().is_none());
    }

    #[test]
    fn redo_after_undo_reapplies() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let mut oplog = Oplog::open(&repo).unwrap();
        let before = repo.snapshot_state().unwrap();
        one_commit(&repo, "a.txt", b"a\n", "first\n");
        let after = repo.snapshot_state().unwrap();
        let head_oid = after.branches["main"];
        oplog
            .record(
                OpKind::Commit {
                    oid: head_oid,
                    message: "first".into(),
                },
                "first".into(),
                Some(&fixed_identity()),
                before,
                after,
            )
            .unwrap();
        oplog.undo(&repo).unwrap();
        let r = oplog.redo(&repo).unwrap();
        assert_eq!(r.redone.as_str(), "op-1");
        assert_eq!(
            repo.refs().read_branch("main").unwrap(),
            Some(head_oid),
            "redo should put main back at the commit"
        );
        assert_eq!(oplog.redo_queue(), &[] as &[OpId]);
        assert_eq!(oplog.active(), &["op-1".parse().unwrap()]);
    }

    #[test]
    fn new_mutation_clears_redo_queue() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let mut oplog = Oplog::open(&repo).unwrap();
        let before = repo.snapshot_state().unwrap();
        one_commit(&repo, "a.txt", b"a\n", "first\n");
        let after = repo.snapshot_state().unwrap();
        oplog
            .record(
                OpKind::Commit {
                    oid: after.branches["main"],
                    message: "first".into(),
                },
                "first".into(),
                Some(&fixed_identity()),
                before,
                after,
            )
            .unwrap();
        oplog.undo(&repo).unwrap();
        assert!(!oplog.redo_queue().is_empty());

        // Doing a new mutation after the undo should clear the redo queue.
        let before2 = repo.snapshot_state().unwrap();
        one_commit(&repo, "b.txt", b"b\n", "second\n");
        let after2 = repo.snapshot_state().unwrap();
        oplog
            .record(
                OpKind::Commit {
                    oid: after2.branches["main"],
                    message: "second".into(),
                },
                "second".into(),
                Some(&fixed_identity()),
                before2,
                after2,
            )
            .unwrap();
        assert!(oplog.redo_queue().is_empty());
        assert!(matches!(
            oplog.redo(&repo).unwrap_err(),
            TenzenError::NothingToRedo
        ));
    }

    #[test]
    fn undo_on_empty_oplog_errors() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let mut oplog = Oplog::open(&repo).unwrap();
        let err = oplog.undo(&repo).unwrap_err();
        assert!(matches!(err, TenzenError::NothingToUndo));
    }
}
