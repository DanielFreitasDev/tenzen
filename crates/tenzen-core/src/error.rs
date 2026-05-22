//! Library-side errors for the Tenzen core.
//!
//! These are plain [`thiserror`] errors. The CLI converts them into
//! [`miette::Diagnostic`] reports for rich terminal output, but library
//! consumers can also use them directly.

use std::path::PathBuf;

use thiserror::Error;

use crate::hash::ObjectId;

/// Errors produced by `tenzen-core` and other Tenzen libraries.
#[derive(Error, Debug)]
#[non_exhaustive]
pub enum TenzenError {
    /// No Tenzen (or Git) repository was found at the given path.
    #[error("repository not found at {path}")]
    RepoNotFound {
        /// Path that was searched.
        path: PathBuf,
    },

    /// A Tenzen repository already exists at this path.
    #[error("a Tenzen repository already exists at {path}")]
    RepoAlreadyExists {
        /// Path containing the existing `.tenzen/` directory.
        path: PathBuf,
    },

    /// A Git repository was discovered where a Tenzen-writable repo was expected.
    ///
    /// Phase 1 supports reading Git repos (via `gix`) but not writing them.
    #[error("Git repository at {path} is read-only in Tenzen")]
    BareRepoUnsupported {
        /// Path containing the `.git/` directory.
        path: PathBuf,
    },

    /// No commit author identity could be resolved.
    ///
    /// `var` is the name of the canonical environment variable that would
    /// have supplied the missing field (e.g. `"TENZEN_AUTHOR_NAME"`).
    #[error("no commit identity configured (missing {var})")]
    MissingIdentity {
        /// Canonical env-var name for the missing field.
        var: &'static str,
    },

    /// `tz commit` was invoked with an empty index — nothing to commit.
    #[error("nothing to commit — the index is empty")]
    EmptyCommit,

    /// A path passed to a write operation escapes the repository root.
    #[error("path is outside the repository: {path}")]
    PathOutsideRepo {
        /// The offending path (as given by the caller).
        path: PathBuf,
    },

    /// An object failed to decode or otherwise violated an invariant.
    #[error("invalid object ({context}): {reason}")]
    InvalidObject {
        /// What was being parsed (e.g. `"tree body"`, `"ObjectId::from_hex"`).
        context: String,
        /// Human-readable explanation of the failure.
        reason: String,
    },

    /// The object store does not contain the requested OID.
    #[error("object not found: {oid}")]
    ObjectNotFound {
        /// Hex form of the missing OID.
        oid: String,
    },

    /// A ref name could not be resolved to an OID.
    #[error("ref not found: {name}")]
    RefNotFound {
        /// The ref name that was looked up (e.g. `"refs/heads/main"`).
        name: String,
    },

    /// `tz branch create` was given a name that is already in use.
    #[error("branch {name:?} already exists")]
    BranchAlreadyExists {
        /// Short branch name (e.g. `"main"`).
        name: String,
    },

    /// `tz branch switch` / `delete` was given a name that does not exist.
    #[error("branch {name:?} not found")]
    BranchNotFound {
        /// Short branch name that was looked up.
        name: String,
    },

    /// An operation needs HEAD to point at a commit but it does not yet
    /// (typical right after `tz init` before the first commit).
    #[error("HEAD has no commits yet")]
    UnbornHead,

    /// A working-tree operation refused to clobber uncommitted changes.
    #[error("uncommitted changes would be overwritten")]
    UncommittedChanges {
        /// Repository-relative paths that block the operation. Includes
        /// both staged and modified entries.
        paths: Vec<String>,
    },

    /// `tz branch delete` refused because the branch's tip is not
    /// reachable from HEAD.
    #[error("branch {name:?} is not fully merged into HEAD")]
    BranchNotMerged {
        /// Short branch name.
        name: String,
        /// OID the unmerged branch points at.
        target: ObjectId,
    },

    /// `tz branch delete` refused because the named branch is currently
    /// checked out.
    #[error("cannot delete the currently checked-out branch {name:?}")]
    CannotDeleteCurrentBranch {
        /// Short branch name.
        name: String,
    },

    /// An I/O error with the path that triggered it attached.
    #[error("i/o error at {path}: {source}")]
    IoAt {
        /// Filesystem path that produced the error.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// An underlying I/O error that we couldn't usefully tag with a path.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    /// `tz undo` was asked to undo, but no active operation is in the oplog.
    #[error("nothing to undo")]
    NothingToUndo,

    /// `tz redo` was asked to redo, but the redo queue is empty (no undo
    /// preceded the call, or a new mutation cleared it).
    #[error("nothing to redo")]
    NothingToRedo,

    /// `tz restore` (or oplog internals) referenced an `op-id` that does
    /// not exist in the log.
    #[error("operation id not found: {op_id}")]
    OpIdNotFound {
        /// Operation id as the user spelled it (e.g. `"op-7"`).
        op_id: String,
    },

    /// The on-disk oplog files could not be parsed.
    #[error("oplog corrupted: {reason}")]
    OplogCorrupted {
        /// Human-readable explanation of the failure.
        reason: String,
    },

    /// `tz merge` was invoked while a previous merge is still pending.
    #[error("a merge is already in progress")]
    MergeInProgress,

    /// `tz merge` refused because the two histories have no common
    /// ancestor (and `--allow-unrelated` was not passed).
    #[error("the two histories have no common ancestor (tip {tip})")]
    MergeUnrelated {
        /// OID of the branch tip the user tried to merge in.
        tip: ObjectId,
    },

    /// `tz resolve` was given a path that has no conflict entry.
    #[error("path is not conflicted: {path}")]
    PathNotConflicted {
        /// The repository-relative path (as given by the caller).
        path: PathBuf,
    },

    /// `MERGE_HEAD` points at an object that is no longer in the store.
    #[error("MERGE_HEAD points at missing object {oid}")]
    MergeHeadMissing {
        /// The missing OID.
        oid: ObjectId,
    },

    /// A feature is recognised but not yet implemented.
    #[error("unsupported feature: {feature}")]
    Unsupported {
        /// The name of the unsupported feature.
        feature: &'static str,
    },

    /// `tz clone`/`tz sync` saw a URL scheme that this phase doesn't
    /// transport (only `file://` and local paths are supported today).
    #[error("network scheme is not supported in this phase: {scheme}")]
    NetworkUnsupportedScheme {
        /// The scheme as given by the caller (e.g. `"https"`).
        scheme: String,
    },

    /// A network-layer error that we couldn't classify more precisely.
    #[error("network error: {reason}")]
    NetworkError {
        /// Human-readable description of the failure.
        reason: String,
    },

    /// `tz sync` (or another remote-aware command) was asked to talk to
    /// a remote that has no entry in `.tenzen/config`.
    #[error("remote {name:?} is not configured")]
    RemoteNotFound {
        /// The remote name as given by the caller.
        name: String,
    },

    /// `tz clone` (or the network layer) tried to add a remote that
    /// already exists.
    #[error("remote {name:?} is already configured")]
    RemoteAlreadyConfigured {
        /// The remote name that clashed.
        name: String,
    },

    /// `tz sync` refused to integrate because the upstream's history is
    /// not a strict descendant of the local branch tip.
    #[error("local branch is not a fast-forward ancestor of the remote (local {local}, remote {remote})")]
    NotFastForward {
        /// OID of the local branch tip.
        local: ObjectId,
        /// OID of the remote-tracking branch tip.
        remote: ObjectId,
    },

    /// The translator encountered a Git tree-entry mode that Phase 5 does
    /// not translate (symlinks `120000`, submodules/gitlinks `160000`).
    #[error("unsupported Git object mode {mode_octal} at {path}")]
    UnsupportedGitObjectMode {
        /// Octal representation of the mode as it appeared on the wire.
        mode_octal: String,
        /// Repository-relative path of the offending entry.
        path: String,
    },

    /// The translator detected a cycle in the commit graph.
    #[error("commit graph cycle at {oid}")]
    CommitGraphCycle {
        /// Hex form of the Git OID where the cycle was detected.
        oid: String,
    },

    /// `tz commit` was signed but no signing key was found on disk.
    #[error("signing key not found at {path}")]
    SigningKeyNotFound {
        /// Path that was checked for the SSH private key.
        path: PathBuf,
    },

    /// The signing backend returned an error (malformed key, encrypted
    /// key, or `ssh-key` parse failure).
    #[error("failed to sign commit: {reason}")]
    SigningFailed {
        /// Human-readable explanation of the failure.
        reason: String,
    },

    /// `tz dependency add` was given a subpath that is already tracked.
    #[error("dependency at {path:?} is already tracked")]
    DependencyAlreadyTracked {
        /// The repo-relative subpath that clashed.
        path: String,
    },

    /// A dependency lookup (e.g. for `tz dependency update`) referenced a
    /// path that has no manifest entry.
    #[error("dependency at {path:?} is not tracked")]
    DependencyNotFound {
        /// The repo-relative subpath that was looked up.
        path: String,
    },

    /// A user-supplied `--ref` did not resolve to any branch or commit
    /// on the upstream.
    #[error("could not resolve dependency ref {spec:?} (not a branch or 64-char commit OID)")]
    DependencyRefNotResolved {
        /// The ref spec as the user wrote it.
        spec: String,
    },
}

/// Convenience [`Result`] alias parameterised on [`TenzenError`].
pub type Result<T, E = TenzenError> = std::result::Result<T, E>;
