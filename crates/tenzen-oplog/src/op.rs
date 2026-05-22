//! Operation-log entry types — the immutable records the oplog persists.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use tenzen_core::{Identity, ObjectId, RefSnapshot, TenzenError};

/// Operation identifier. Sequential, of the form `op-<N>` where `<N>`
/// counts from 1.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub struct OpId(String);

impl OpId {
    /// Constructs an [`OpId`] from the 1-based sequence number `n`.
    pub fn from_sequence(n: u64) -> Self {
        Self(format!("op-{n}"))
    }

    /// Returns the identifier as a string slice (`"op-7"`).
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for OpId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for OpId {
    type Err = TenzenError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if !s.starts_with("op-") {
            return Err(TenzenError::OpIdNotFound {
                op_id: s.to_string(),
            });
        }
        let tail = &s[3..];
        if tail.is_empty() || !tail.chars().all(|c| c.is_ascii_digit()) {
            return Err(TenzenError::OpIdNotFound {
                op_id: s.to_string(),
            });
        }
        Ok(Self(s.to_string()))
    }
}

/// Serializable snapshot of an [`Identity`] — just name + email, no
/// timestamp (the oplog entry already has its own).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentitySnapshot {
    /// Display name (e.g. `"Alice"`).
    pub name: String,
    /// Email address (e.g. `"alice@example.com"`).
    pub email: String,
}

impl From<&Identity> for IdentitySnapshot {
    fn from(id: &Identity) -> Self {
        Self {
            name: id.name.clone(),
            email: id.email.clone(),
        }
    }
}

/// Kind of operation an oplog entry records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OpKind {
    /// `tz stage <paths>` — paths added to the index.
    Stage {
        /// Repository-relative paths staged.
        paths: Vec<String>,
    },
    /// `tz unstage <paths>` — paths removed from the index.
    Unstage {
        /// Repository-relative paths unstaged.
        paths: Vec<String>,
    },
    /// `tz commit` — new commit recorded.
    Commit {
        /// OID of the new commit.
        oid: ObjectId,
        /// Commit message subject (first line).
        message: String,
    },
    /// `tz branch create <name>`.
    BranchCreate {
        /// Branch name.
        name: String,
        /// OID the branch was created at.
        target: ObjectId,
    },
    /// `tz branch switch <name>`.
    BranchSwitch {
        /// Branch HEAD was on previously (or `None` if detached).
        from: Option<String>,
        /// Branch HEAD is now on.
        to: String,
        /// OID `to` resolved to.
        target: ObjectId,
    },
    /// `tz branch delete <name>`.
    BranchDelete {
        /// Branch name that was deleted.
        name: String,
        /// OID the branch was pointing at when deleted.
        target: ObjectId,
        /// Whether `-f` / `--force` was used.
        force: bool,
    },
    /// `tz undo` — reverts the most recent active mutation.
    Undo {
        /// `op_id` of the entry that was undone.
        target: OpId,
    },
    /// `tz redo` — re-applies the most recently undone mutation.
    Redo {
        /// `op_id` of the entry that was re-applied.
        target: OpId,
    },
    /// `tz restore <op-id>` — jumps to a specific entry's after-state.
    Restore {
        /// `op_id` the user restored to.
        target: OpId,
    },
    /// `tz merge <branch>` — three-way (or fast-forward) merge.
    Merge {
        /// Branch that was merged in.
        branch: String,
        /// Merge base OID, if any.
        base: Option<ObjectId>,
        /// New merge commit OID. `None` for `AlreadyUpToDate`,
        /// `FastForward`, or `ThreeWayConflicted` outcomes.
        commit_oid: Option<ObjectId>,
        /// Whether the merge left conflicts pending in the index.
        conflicted: bool,
    },
    /// `tz resolve <path>` — a conflict was marked resolved.
    Resolve {
        /// Repository-relative path that was resolved.
        path: String,
    },
    /// `tz clone <url>` — repository cloned from a remote.
    Clone {
        /// URL the repository was cloned from.
        url: String,
        /// Branch name that became the local default (e.g. `"main"`).
        default_branch: String,
        /// OID HEAD resolved to after the clone.
        head_oid: ObjectId,
        /// Number of remote branches that were fetched.
        branches_fetched: usize,
    },
    /// `tz sync` (fetch step) — remote-tracking refs updated.
    Fetch {
        /// Remote name (e.g. `"origin"`).
        remote: String,
        /// Per-branch updates applied to `refs/remotes/<remote>/*`.
        ref_updates: Vec<RefUpdate>,
    },
    /// `tz sync` (orchestration entry) — fetch + optional fast-forward.
    Sync {
        /// Remote name that was synced with.
        remote: String,
        /// If a fast-forward occurred, which branch moved and how.
        fast_forwarded: Option<BranchUpdate>,
    },
    /// `tz large track <patterns>` — added globs to `[large]` in
    /// `.tenzen/large.toml`.
    LargeTrack {
        /// Glob patterns that were appended to the large-file rules.
        patterns: Vec<String>,
    },
    /// `tz sparse set <patterns>` — replaced `[sparse].patterns`.
    SparseSet {
        /// The full new pattern list (replaces whatever was there).
        patterns: Vec<String>,
    },
    /// `tz sparse clear` — emptied the sparse pattern list.
    SparseClear,
    /// `tz maintenance run` — pruned unreachable loose and large objects.
    MaintenanceRun {
        /// Number of loose objects deleted from `.tenzen/objects/`.
        loose_pruned: u64,
        /// Number of large objects deleted from `.tenzen/large-objects/`.
        large_pruned: u64,
        /// Total bytes reclaimed from the large-file store.
        large_bytes_pruned: u64,
    },
    /// `tz config signing on|off` — toggled commit signing.
    ConfigSigningToggled {
        /// Whether signing is now enabled.
        enabled: bool,
    },
    /// `tz dependency add <path> <url> --ref <ref>` — added and pinned
    /// a new versioned dependency.
    DependencyAdd {
        /// Local subpath where the dependency lives (e.g. `libs/parser`).
        path: String,
        /// Upstream URL.
        url: String,
        /// Ref the user pinned to (branch name or commit OID).
        r#ref: String,
        /// Commit OID `ref` resolved to at add time.
        commit_oid: ObjectId,
    },
    /// `tz dependency update` — re-resolved branch-pinned deps.
    DependencyUpdate {
        /// Number of dependencies whose lock entry actually advanced.
        count: usize,
    },
    /// `tz dependency lock` — regenerated `tenzen.lock` from the manifest.
    DependencyLock,
    /// `tz push` — wrote local branches back to a remote.
    Push {
        /// Remote name (e.g. `"origin"`).
        remote: String,
        /// Branch that was pushed.
        branch: String,
        /// Tenzen OID at the local tip the push advertised.
        oid: ObjectId,
        /// Whether the push fast-forwarded a previous tip or wrote a
        /// new ref.
        update: Option<BranchUpdate>,
    },
    /// `tz commit --amend` — replaced HEAD's commit with a rewritten one.
    CommitAmend {
        /// Old commit OID (the commit being replaced).
        old_oid: ObjectId,
        /// New commit OID (the rewritten commit).
        new_oid: ObjectId,
        /// Change-id that was preserved across the amend.
        change_id: ObjectId,
    },
    /// `tz history rewrite` or descendant auto-rebase after an amend —
    /// replayed one or more commits onto a new base, producing a list
    /// of rewrites.
    Rebase {
        /// Per-commit rewrites: `(old, new, change_id)`.
        rewrites: Vec<RebaseRewrite>,
    },
}

/// One rewrite recorded inside an [`OpKind::Rebase`] entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebaseRewrite {
    /// Original commit OID.
    pub old: ObjectId,
    /// Rewritten commit OID.
    pub new: ObjectId,
    /// Change-id preserved across the rewrite.
    pub change_id: ObjectId,
}

/// One remote-tracking ref update inside an [`OpKind::Fetch`] entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefUpdate {
    /// Branch name (short form, e.g. `"main"`).
    pub branch: String,
    /// Previous OID, if the ref already existed before the fetch.
    pub from: Option<ObjectId>,
    /// New OID the ref now points at.
    pub to: ObjectId,
}

/// A local-branch fast-forward update recorded by [`OpKind::Sync`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchUpdate {
    /// Branch that was advanced.
    pub branch: String,
    /// OID before the advance.
    pub from: ObjectId,
    /// OID the branch now points at.
    pub to: ObjectId,
}

impl OpKind {
    /// Whether this kind is a "mutation" (Stage / Unstage / Commit /
    /// Branch*) — the kinds the oplog's active set tracks. Undo / Redo /
    /// Restore are navigation events, not mutations.
    pub fn is_mutation(&self) -> bool {
        !matches!(
            self,
            Self::Undo { .. } | Self::Redo { .. } | Self::Restore { .. }
        )
    }
}

/// One immutable entry in the operation log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpEntry {
    /// Stable identifier (`"op-7"`).
    pub op_id: OpId,
    /// Unix seconds at which the entry was recorded.
    pub timestamp_unix: i64,
    /// What kind of operation this entry records.
    pub kind: OpKind,
    /// Short human-readable summary (used by `tz oplog`).
    pub description: String,
    /// Who performed the operation, if a Tenzen identity was resolvable.
    pub identity: Option<IdentitySnapshot>,
    /// Full repository state immediately before the operation.
    pub before: RefSnapshot,
    /// Full repository state immediately after the operation.
    pub after: RefSnapshot,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn op_id_round_trip() {
        let id: OpId = "op-42".parse().unwrap();
        assert_eq!(id.as_str(), "op-42");
        assert_eq!(id, OpId::from_sequence(42));
    }

    #[test]
    fn op_id_rejects_garbage() {
        assert!("hello".parse::<OpId>().is_err());
        assert!("op-".parse::<OpId>().is_err());
        assert!("op-abc".parse::<OpId>().is_err());
    }

    #[test]
    fn is_mutation_partitions_kinds() {
        let undo = OpKind::Undo {
            target: OpId::from_sequence(1),
        };
        assert!(!undo.is_mutation());
        let stage = OpKind::Stage {
            paths: vec!["a".into()],
        };
        assert!(stage.is_mutation());
    }

    #[test]
    fn phase7_kinds_are_mutations_and_round_trip_through_json() {
        use tenzen_core::ObjectId;
        let kinds = vec![
            OpKind::ConfigSigningToggled { enabled: true },
            OpKind::DependencyAdd {
                path: "libs/parser".to_string(),
                url: "file:///parser.git".to_string(),
                r#ref: "v2.1.0".to_string(),
                commit_oid: ObjectId::hash_bytes(b"x"),
            },
            OpKind::DependencyUpdate { count: 2 },
            OpKind::DependencyLock,
        ];
        for kind in kinds {
            assert!(kind.is_mutation());
            let json = serde_json::to_string(&kind).unwrap();
            let round: OpKind = serde_json::from_str(&json).unwrap();
            assert_eq!(round, kind);
        }
    }

    #[test]
    fn phase6_kinds_are_mutations_and_round_trip_through_json() {
        let kinds = vec![
            OpKind::LargeTrack {
                patterns: vec!["*.bin".to_string()],
            },
            OpKind::SparseSet {
                patterns: vec!["src/**".to_string()],
            },
            OpKind::SparseClear,
            OpKind::MaintenanceRun {
                loose_pruned: 3,
                large_pruned: 1,
                large_bytes_pruned: 10_000,
            },
        ];
        for kind in kinds {
            assert!(kind.is_mutation());
            let json = serde_json::to_string(&kind).unwrap();
            let round: OpKind = serde_json::from_str(&json).unwrap();
            assert_eq!(round, kind);
        }
    }
}
