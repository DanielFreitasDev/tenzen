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

/// Pass-through wrapper for any other [`TenzenError`] variant.
#[derive(Error, Debug, Diagnostic)]
#[error(transparent)]
#[diagnostic(code(tenzen::cli::core))]
pub struct CoreError(#[from] pub TenzenError);

/// Converts any [`TenzenError`] into the right [`miette::Report`].
pub fn report(err: TenzenError) -> miette::Report {
    match err {
        TenzenError::RepoAlreadyExists { path } => RepoAlreadyExists { path }.into(),
        TenzenError::RepoNotFound { path } => RepoNotFoundDiag { path }.into(),
        TenzenError::MissingIdentity { var } => MissingIdentity { var }.into(),
        TenzenError::EmptyCommit => EmptyCommit.into(),
        TenzenError::PathOutsideRepo { path } => PathOutsideRepo { path }.into(),
        TenzenError::BareRepoUnsupported { path } => GitRepoReadOnly { path }.into(),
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
