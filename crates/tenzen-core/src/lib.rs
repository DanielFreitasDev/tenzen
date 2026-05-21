//! `tenzen-core` — repository model, refs, and index.
//!
//! Phase 0 only exposes the error skeleton and a `version()` helper.
//! Subsequent phases will add the object model, the index, and the
//! public repository API described in `tenzen.md`.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod error;

pub use error::{Result, TenzenError};

/// Returns the `tenzen-core` crate's semantic version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_non_empty() {
        assert!(!version().is_empty());
    }

    #[test]
    fn unsupported_error_formats_with_feature_name() {
        let err = TenzenError::Unsupported { feature: "tui" };
        assert!(err.to_string().contains("tui"));
    }
}
