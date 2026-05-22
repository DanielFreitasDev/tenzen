//! CLI-facing diagnostics.
//!
//! Library code in `tenzen-core` raises plain [`thiserror`] errors; this
//! module wraps them in [`miette::Diagnostic`] reports with actionable
//! `help(...)` text. The [`report`] function is the conversion point —
//! every CLI handler funnels [`tenzen_core::TenzenError`] through it.

// `miette::Diagnostic` derive on Rust 1.93 emits internal `let path = ...;`
// rebindings that trip rustc's `unused_assignments` lint. The spans point
// at our struct fields, but the false positive is in the generated code,
// not our source. Carve out the lint here only.
#![allow(unused_assignments)]

use std::path::PathBuf;

use miette::Diagnostic;
use tenzen_core::TenzenError;
use thiserror::Error;

/// Returned by every Phase 0 subcommand stub.
#[derive(Error, Debug, Diagnostic)]
#[error("command not yet implemented: {command}")]
#[diagnostic(
    code(tenzen::cli::not_implemented),
    help(
        "This subcommand is part of the Tenzen roadmap but is not implemented yet. \
         See `tenzen.md` for the phase that delivers `{command}`."
    )
)]
pub struct NotImplemented {
    /// The fully-qualified command path, e.g. `"tz commit undo"`.
    pub command: &'static str,
}

/// Convenience: build and return a [`NotImplemented`] error.
pub fn not_implemented(command: &'static str) -> miette::Result<()> {
    Err(NotImplemented { command }.into())
}

/// `tz init` ran in a directory that already contains a Tenzen repo.
#[derive(Error, Debug, Diagnostic)]
#[error("a Tenzen repository already exists at {path}")]
#[diagnostic(
    code(tenzen::cli::repo_already_exists),
    help(
        "remove the existing `.tenzen/` directory if you really want to reinitialise — \
         note that this discards the current repository."
    )
)]
pub struct RepoAlreadyExists {
    /// Path containing the existing `.tenzen/`.
    pub path: PathBuf,
}

/// A write-class command ran outside a Tenzen repo.
#[derive(Error, Debug, Diagnostic)]
#[error("no Tenzen repository found at {path}")]
#[diagnostic(
    code(tenzen::cli::repo_not_found),
    help("run `tz init` to create one, or `cd` into an existing Tenzen repository.")
)]
pub struct RepoNotFoundDiag {
    /// Path the discovery walked from.
    pub path: PathBuf,
}

/// `tz commit` couldn't determine an author identity.
#[derive(Error, Debug, Diagnostic)]
#[error("no commit identity configured ({var})")]
#[diagnostic(
    code(tenzen::cli::missing_identity),
    help(
        "set TENZEN_AUTHOR_NAME and TENZEN_AUTHOR_EMAIL in your environment, or \
         add a `[user]` table to `.tenzen/config` (`tz config` lands in a later phase)."
    )
)]
pub struct MissingIdentity {
    /// Canonical env-var name for the missing field (e.g. `"TENZEN_AUTHOR_EMAIL"`).
    pub var: &'static str,
}

/// `tz commit` ran with an empty index.
#[derive(Error, Debug, Diagnostic)]
#[error("nothing to commit — the index is empty")]
#[diagnostic(
    code(tenzen::cli::empty_commit),
    help("stage some files with `tz stage <path>` first.")
)]
pub struct EmptyCommit;

/// `tz stage` (or similar) was passed a path outside the repository.
#[derive(Error, Debug, Diagnostic)]
#[error("path is outside the Tenzen repository: {}", path.display())]
#[diagnostic(
    code(tenzen::cli::path_outside_repo),
    help("stage paths that live under the repository root.")
)]
pub struct PathOutsideRepo {
    /// The offending path.
    pub path: PathBuf,
}

/// A write-class command was invoked in a `.git/`-only directory.
#[derive(Error, Debug, Diagnostic)]
#[error("this is a Git repository at {} — Tenzen can only read it", path.display())]
#[diagnostic(
    code(tenzen::cli::git_repo_read_only),
    help(
        "Phase 1 only reads Git repositories. `tz init` here would create a \
         Tenzen repo alongside `.git/`; a richer `tz import` flow ships in a later phase."
    )
)]
pub struct GitRepoReadOnly {
    /// Path containing the `.git/`.
    pub path: PathBuf,
}

/// `tz branch create` clashed with an existing branch.
#[derive(Error, Debug, Diagnostic)]
#[error("branch {name:?} already exists")]
#[diagnostic(
    code(tenzen::cli::branch_already_exists),
    help("pick a different name, or delete the existing branch with `tz branch delete <name>`.")
)]
pub struct BranchAlreadyExists {
    /// Short branch name.
    pub name: String,
}

/// `tz branch switch` / `delete` looked up a name that doesn't exist.
#[derive(Error, Debug, Diagnostic)]
#[error("branch {name:?} not found")]
#[diagnostic(
    code(tenzen::cli::branch_not_found),
    help("run `tz branch list` to see available branches.")
)]
pub struct BranchNotFound {
    /// Short branch name.
    pub name: String,
}

/// An operation needs a commit at HEAD but the branch is still unborn.
#[derive(Error, Debug, Diagnostic)]
#[error("HEAD has no commits yet")]
#[diagnostic(
    code(tenzen::cli::unborn_head),
    help("create the first commit with `tz commit -m \"...\"` before running this command.")
)]
pub struct UnbornHead;

/// `tz branch switch` was refused because of pending changes.
#[derive(Error, Debug, Diagnostic)]
#[error("uncommitted changes would be overwritten by switch:\n{}", format_paths(.paths))]
#[diagnostic(
    code(tenzen::cli::uncommitted_changes),
    help(
        "commit them with `tz commit -m \"...\"`, unstage with `tz unstage <path>`, \
         or discard the changes before switching."
    )
)]
pub struct UncommittedChanges {
    /// Repository-relative paths that block the operation.
    pub paths: Vec<String>,
}

fn format_paths(paths: &[String]) -> String {
    let mut out = String::new();
    for p in paths {
        out.push_str("  - ");
        out.push_str(p);
        out.push('\n');
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}

/// `tz branch delete` refused because the branch is not merged into HEAD.
#[derive(Error, Debug, Diagnostic)]
#[error("branch {name:?} is not fully merged into HEAD (was {target})")]
#[diagnostic(
    code(tenzen::cli::branch_not_merged),
    help("if you really want to discard the branch's commits, force it with `tz branch delete -f {name}`.")
)]
pub struct BranchNotMerged {
    /// Short branch name.
    pub name: String,
    /// OID of the branch tip.
    pub target: String,
}

/// `tz branch delete` refused because the branch is currently checked out.
#[derive(Error, Debug, Diagnostic)]
#[error("cannot delete the currently checked-out branch {name:?}")]
#[diagnostic(
    code(tenzen::cli::cannot_delete_current_branch),
    help("switch to a different branch first (e.g. `tz branch switch main`).")
)]
pub struct CannotDeleteCurrentBranch {
    /// Short branch name.
    pub name: String,
}

/// `tz undo` was called with an empty active oplog.
#[derive(Error, Debug, Diagnostic)]
#[error("nothing to undo")]
#[diagnostic(
    code(tenzen::cli::nothing_to_undo),
    help("the operation log is empty — there is no operation to revert.")
)]
pub struct NothingToUndo;

/// `tz redo` was called when no undone operation is available.
#[derive(Error, Debug, Diagnostic)]
#[error("nothing to redo")]
#[diagnostic(
    code(tenzen::cli::nothing_to_redo),
    help(
        "no undone operation is available — either you have not run `tz undo` yet, or a new \
         mutation cleared the redo queue."
    )
)]
pub struct NothingToRedo;

/// `tz restore` was given an op-id that does not exist.
#[derive(Error, Debug, Diagnostic)]
#[error("operation id not found: {op_id}")]
#[diagnostic(
    code(tenzen::cli::op_id_not_found),
    help("run `tz oplog` to see the valid op-ids.")
)]
pub struct OpIdNotFound {
    /// The id the caller passed (e.g. `"op-7"`).
    pub op_id: String,
}

/// On-disk oplog files were malformed.
#[derive(Error, Debug, Diagnostic)]
#[error("oplog corrupted: {reason}")]
#[diagnostic(
    code(tenzen::cli::oplog_corrupted),
    help(
        "the operation log files under `.tenzen/oplog/` could not be parsed. If you believe \
         this is a Tenzen bug, please report it with the failing file attached."
    )
)]
pub struct OplogCorrupted {
    /// Human-readable explanation of the parse failure.
    pub reason: String,
}

/// `tz merge` refused because a previous merge is still pending.
#[derive(Error, Debug, Diagnostic)]
#[error("a merge is already in progress")]
#[diagnostic(
    code(tenzen::cli::merge_in_progress),
    help(
        "resolve the pending conflicts with `tz resolve <path>` and then `tz commit`, or run \
         `tz undo` to discard the in-progress merge."
    )
)]
pub struct MergeInProgress;

/// `tz merge` refused because the two histories share no common ancestor.
#[derive(Error, Debug, Diagnostic)]
#[error("the two histories have no common ancestor (tip {tip})")]
#[diagnostic(
    code(tenzen::cli::merge_unrelated),
    help(
        "if you really want to merge unrelated histories, re-run with `--allow-unrelated`. \
         This typically only makes sense after deliberately joining two independently-developed \
         lines of history."
    )
)]
pub struct MergeUnrelated {
    /// OID of the branch tip the user tried to merge in.
    pub tip: String,
}

/// `tz resolve` was given a path that has no conflict entry.
#[derive(Error, Debug, Diagnostic)]
#[error("path is not conflicted: {}", path.display())]
#[diagnostic(
    code(tenzen::cli::path_not_conflicted),
    help("run `tz conflicts` to see the paths that need resolving.")
)]
pub struct PathNotConflicted {
    /// The offending path.
    pub path: std::path::PathBuf,
}

/// `MERGE_HEAD` points at an OID that is no longer in the object store.
#[derive(Error, Debug, Diagnostic)]
#[error("MERGE_HEAD points at missing object {oid}")]
#[diagnostic(
    code(tenzen::cli::merge_head_missing),
    help(
        "the in-progress merge target is no longer in the object store. Run `tz undo` to \
         abandon the merge, then re-run `tz merge`."
    )
)]
pub struct MergeHeadMissing {
    /// Hex form of the missing OID.
    pub oid: String,
}

/// `tz clone`/`tz sync` was handed a URL whose scheme is not wired yet.
#[derive(Error, Debug, Diagnostic)]
#[error("network scheme {scheme:?} is not supported yet")]
#[diagnostic(
    code(tenzen::cli::network_unsupported_scheme),
    help(
        "Phase 5 only supports `file://` URLs and plain filesystem paths. \
         HTTPS and SSH transports land in a follow-up phase."
    )
)]
pub struct NetworkUnsupportedScheme {
    /// The scheme as parsed from the URL.
    pub scheme: String,
}

/// Any other network-layer failure that we couldn't classify more precisely.
#[derive(Error, Debug, Diagnostic)]
#[error("network error: {reason}")]
#[diagnostic(
    code(tenzen::cli::network_error),
    help("check the URL or filesystem path is reachable and is a valid Git repository.")
)]
pub struct NetworkError {
    /// Human-readable description.
    pub reason: String,
}

/// `tz sync` (or another remote-aware command) was pointed at a remote
/// that has no entry in `.tenzen/config`.
#[derive(Error, Debug, Diagnostic)]
#[error("remote {name:?} is not configured")]
#[diagnostic(
    code(tenzen::cli::remote_not_found),
    help(
        "configure the remote first (today: re-run `tz clone <url>` to set up `origin`; \
         a richer `tz remote add` lands in a follow-up phase)."
    )
)]
pub struct RemoteNotFound {
    /// Remote name the caller passed.
    pub name: String,
}

/// `tz clone` tried to add a remote whose name is already taken.
#[derive(Error, Debug, Diagnostic)]
#[error("remote {name:?} is already configured")]
#[diagnostic(
    code(tenzen::cli::remote_already_configured),
    help("pick a different remote name, or remove the existing entry from `.tenzen/config`.")
)]
pub struct RemoteAlreadyConfigured {
    /// The clashing remote name.
    pub name: String,
}

/// `tz sync` refused to integrate because the local branch is not a
/// strict ancestor of the remote-tracking branch.
#[derive(Error, Debug, Diagnostic)]
#[error(
    "local branch is not a fast-forward ancestor of the remote (local {local}, remote {remote})"
)]
#[diagnostic(
    code(tenzen::cli::not_fast_forward),
    help(
        "the histories have diverged. Merge the remote branch yourself with \
         `tz merge origin/<branch>`, then re-run `tz sync` if you want to push the result."
    )
)]
pub struct NotFastForward {
    /// Hex form of the local branch tip.
    pub local: String,
    /// Hex form of the remote-tracking ref.
    pub remote: String,
}

/// The translator encountered a Git mode it does not yet handle.
#[derive(Error, Debug, Diagnostic)]
#[error("unsupported Git object mode {mode_octal} at {path}")]
#[diagnostic(
    code(tenzen::cli::unsupported_git_object_mode),
    help(
        "Phase 5 translates only `100644`, `100755` (regular files) and `40000` (subtrees). \
         Symlinks (`120000`) and submodules (`160000`) land in a follow-up phase."
    )
)]
pub struct UnsupportedGitObjectMode {
    /// Octal mode as it appeared on the wire.
    pub mode_octal: String,
    /// Repository-relative path that triggered the rejection.
    pub path: String,
}

/// The translator detected a cycle in the commit graph.
#[derive(Error, Debug, Diagnostic)]
#[error("commit graph cycle at {oid}")]
#[diagnostic(
    code(tenzen::cli::commit_graph_cycle),
    help("the remote repository's commit graph is malformed. Report this with the URL attached.")
)]
pub struct CommitGraphCycle {
    /// Hex form of the offending Git OID.
    pub oid: String,
}

/// `tz commit` was asked to sign but no key was found on disk.
#[derive(Error, Debug, Diagnostic)]
#[error("signing key not found at {}", path.display())]
#[diagnostic(
    code(tenzen::cli::signing_key_not_found),
    help(
        "set `signing.key_path` in `.tenzen/config`, place an Ed25519 key at `~/.ssh/id_ed25519`, \
         or disable signing with `tz config signing off`."
    )
)]
pub struct SigningKeyNotFound {
    /// The path that was checked.
    pub path: PathBuf,
}

/// The SSH signing backend errored out.
#[derive(Error, Debug, Diagnostic)]
#[error("failed to sign commit: {reason}")]
#[diagnostic(
    code(tenzen::cli::signing_failed),
    help(
        "the SSH key may be passphrase-protected (unsupported in Phase 7), encrypted, or \
         malformed. Try a passphrase-less Ed25519 key generated with `ssh-keygen -t ed25519 -N \"\"`."
    )
)]
pub struct SigningFailed {
    /// Human-readable description of the failure.
    pub reason: String,
}

/// `tz dependency add` clashed with an existing entry at the same subpath.
#[derive(Error, Debug, Diagnostic)]
#[error("dependency at {path:?} is already tracked")]
#[diagnostic(
    code(tenzen::cli::dependency_already_tracked),
    help(
        "remove the existing entry from `.tenzen/dependencies.toml` (and delete the on-disk \
         checkout if you really want to start over) before re-adding."
    )
)]
pub struct DependencyAlreadyTracked {
    /// The repo-relative subpath that clashed.
    pub path: String,
}

/// A dependency lookup referenced a path that has no manifest entry.
#[derive(Error, Debug, Diagnostic)]
#[error("dependency at {path:?} is not tracked")]
#[diagnostic(
    code(tenzen::cli::dependency_not_found),
    help("inspect `.tenzen/dependencies.toml` to see which dependencies are registered.")
)]
pub struct DependencyNotFoundDiag {
    /// The repo-relative subpath that was looked up.
    pub path: String,
}

/// A user-supplied `--ref` didn't resolve to anything on the upstream.
#[derive(Error, Debug, Diagnostic)]
#[error("could not resolve dependency ref {spec:?}")]
#[diagnostic(
    code(tenzen::cli::dependency_ref_not_resolved),
    help(
        "use a branch name that exists on the upstream, or a full 64-character commit OID. \
         Tag-ref support lands in a follow-up phase."
    )
)]
pub struct DependencyRefNotResolved {
    /// The ref spec as the user wrote it.
    pub spec: String,
}

/// Pass-through wrapper for any other [`TenzenError`] variant.
#[derive(Error, Debug, Diagnostic)]
#[error(transparent)]
#[diagnostic(code(tenzen::cli::core))]
pub struct CoreError(#[from] pub TenzenError);

/// Extracts the "did you mean" suggestion from a [`miette::Report`],
/// when present, for inclusion in JSON error envelopes.
///
/// Only the suggestion-carrying diagnostics (added in Phase 9) return a
/// non-empty value here.
#[must_use]
pub fn extract_suggestion(report: &miette::Report) -> Option<String> {
    if let Some(d) = report.downcast_ref::<BranchNotFoundWithSuggestion>() {
        return Some(d.suggestion.clone());
    }
    if let Some(d) = report.downcast_ref::<RemoteNotFoundWithSuggestion>() {
        return Some(d.suggestion.clone());
    }
    None
}

/// `tz branch switch <typo>` — wraps [`BranchNotFound`] with a Levenshtein-derived hint.
#[derive(Error, Debug, Diagnostic)]
#[error("branch {name:?} not found — did you mean `{suggestion}`?")]
#[diagnostic(
    code(tenzen::cli::branch_not_found),
    help("run `tz branch list` to see available branches.")
)]
pub struct BranchNotFoundWithSuggestion {
    /// The name the user typed.
    pub name: String,
    /// The closest matching branch we found.
    pub suggestion: String,
}

/// `tz sync <typo>` — wraps [`RemoteNotFound`] with a Levenshtein-derived hint.
#[derive(Error, Debug, Diagnostic)]
#[error("remote {name:?} is not configured — did you mean `{suggestion}`?")]
#[diagnostic(
    code(tenzen::cli::remote_not_found),
    help("inspect `.tenzen/config` for the list of configured remotes.")
)]
pub struct RemoteNotFoundWithSuggestion {
    /// The name the user typed.
    pub name: String,
    /// The closest matching remote we found.
    pub suggestion: String,
}

/// `--output json` was combined with an interactive `--ui` flag.
#[derive(Error, Debug, Diagnostic)]
#[error("`--output json` cannot be combined with the interactive `--ui` flag")]
#[diagnostic(
    code(tenzen::cli::interactive_only),
    help("re-run without `--ui` to get JSON output, or drop `--output json` to open the TUI.")
)]
pub struct InteractiveOnly {
    /// The command path that was invoked, e.g. `"tz status"`.
    pub command: &'static str,
}

/// Converts any [`TenzenError`] into the right [`miette::Report`].
pub fn report(err: TenzenError) -> miette::Report {
    match err {
        TenzenError::RepoAlreadyExists { path } => RepoAlreadyExists { path }.into(),
        TenzenError::RepoNotFound { path } => RepoNotFoundDiag { path }.into(),
        TenzenError::MissingIdentity { var } => MissingIdentity { var }.into(),
        TenzenError::EmptyCommit => EmptyCommit.into(),
        TenzenError::PathOutsideRepo { path } => PathOutsideRepo { path }.into(),
        TenzenError::BareRepoUnsupported { path } => GitRepoReadOnly { path }.into(),
        TenzenError::BranchAlreadyExists { name } => BranchAlreadyExists { name }.into(),
        TenzenError::BranchNotFound { name } => BranchNotFound { name }.into(),
        TenzenError::UnbornHead => UnbornHead.into(),
        TenzenError::UncommittedChanges { paths } => UncommittedChanges { paths }.into(),
        TenzenError::BranchNotMerged { name, target } => BranchNotMerged {
            name,
            target: target.to_hex(),
        }
        .into(),
        TenzenError::CannotDeleteCurrentBranch { name } => {
            CannotDeleteCurrentBranch { name }.into()
        }
        TenzenError::NothingToUndo => NothingToUndo.into(),
        TenzenError::NothingToRedo => NothingToRedo.into(),
        TenzenError::OpIdNotFound { op_id } => OpIdNotFound { op_id }.into(),
        TenzenError::OplogCorrupted { reason } => OplogCorrupted { reason }.into(),
        TenzenError::MergeInProgress => MergeInProgress.into(),
        TenzenError::MergeUnrelated { tip } => MergeUnrelated { tip: tip.to_hex() }.into(),
        TenzenError::PathNotConflicted { path } => PathNotConflicted { path }.into(),
        TenzenError::MergeHeadMissing { oid } => MergeHeadMissing { oid: oid.to_hex() }.into(),
        TenzenError::NetworkUnsupportedScheme { scheme } => {
            NetworkUnsupportedScheme { scheme }.into()
        }
        TenzenError::NetworkError { reason } => NetworkError { reason }.into(),
        TenzenError::RemoteNotFound { name } => RemoteNotFound { name }.into(),
        TenzenError::RemoteAlreadyConfigured { name } => RemoteAlreadyConfigured { name }.into(),
        TenzenError::NotFastForward { local, remote } => NotFastForward {
            local: local.to_hex(),
            remote: remote.to_hex(),
        }
        .into(),
        TenzenError::UnsupportedGitObjectMode { mode_octal, path } => {
            UnsupportedGitObjectMode { mode_octal, path }.into()
        }
        TenzenError::CommitGraphCycle { oid } => CommitGraphCycle { oid }.into(),
        TenzenError::SigningKeyNotFound { path } => SigningKeyNotFound { path }.into(),
        TenzenError::SigningFailed { reason } => SigningFailed { reason }.into(),
        TenzenError::DependencyAlreadyTracked { path } => DependencyAlreadyTracked { path }.into(),
        TenzenError::DependencyNotFound { path } => DependencyNotFoundDiag { path }.into(),
        TenzenError::DependencyRefNotResolved { spec } => DependencyRefNotResolved { spec }.into(),
        other => CoreError(other).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_implemented_message_contains_command() {
        let err = NotImplemented {
            command: "tz status",
        };
        assert!(err.to_string().contains("tz status"));
    }

    #[test]
    fn not_implemented_helper_returns_err() {
        let result = not_implemented("tz status");
        assert!(result.is_err());
    }

    #[test]
    fn report_maps_repo_already_exists() {
        let r = report(TenzenError::RepoAlreadyExists {
            path: PathBuf::from("/x"),
        });
        let msg = format!("{r:?}");
        assert!(msg.contains("repo_already_exists"));
    }

    #[test]
    fn report_maps_missing_identity_with_var_name() {
        let r = report(TenzenError::MissingIdentity {
            var: tenzen_core::ENV_AUTHOR_NAME,
        });
        let msg = format!("{r:?}");
        assert!(msg.contains("missing_identity"));
        assert!(msg.contains(tenzen_core::ENV_AUTHOR_NAME));
    }

    #[test]
    fn report_maps_path_outside_repo() {
        let r = report(TenzenError::PathOutsideRepo {
            path: PathBuf::from("../outside"),
        });
        let msg = format!("{r:?}");
        assert!(msg.contains("path_outside_repo"));
    }

    #[test]
    fn report_falls_back_to_core_wrapper() {
        let r = report(TenzenError::Unsupported { feature: "x" });
        let msg = format!("{r:?}");
        assert!(msg.contains("tenzen::cli::core"));
    }
}
