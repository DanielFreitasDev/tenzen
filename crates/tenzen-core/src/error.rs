//! Library-side errors for the Tenzen core.
//!
//! These are plain [`thiserror`] errors. The CLI converts them into
//! [`miette::Diagnostic`] reports for rich terminal output, but library
//! consumers can also use them directly.

use std::path::PathBuf;

use thiserror::Error;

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

    /// A feature is recognised but not yet implemented.
    #[error("unsupported feature: {feature}")]
    Unsupported {
        /// The name of the unsupported feature.
        feature: &'static str,
    },
}

/// Convenience [`Result`] alias parameterised on [`TenzenError`].
pub type Result<T, E = TenzenError> = std::result::Result<T, E>;
