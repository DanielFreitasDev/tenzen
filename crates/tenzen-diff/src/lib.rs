//! `tenzen-diff` — diff and merge engine, with conflicts as first-class objects.
//!
//! Phase 0 only exposes a `version()` helper. Text diff (Myers / Histogram)
//! and the conflict object model arrive in Phase 2 and Phase 4.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub use tenzen_core::TenzenError as Error;

/// Returns the `tenzen-diff` crate's semantic version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_non_empty() {
        assert!(!super::version().is_empty());
    }
}
