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

    /// An underlying I/O error.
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
