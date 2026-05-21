//! `tenzen-tui` — terminal user interface for Tenzen (ratatui-based).
//!
//! Phase 0 only exposes a `version()` helper. The diff viewer, history
//! graph, conflict resolver, interactive status, and visual oplog
//! screens arrive in Phase 8.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub use tenzen_core::TenzenError as Error;

/// Returns the `tenzen-tui` crate's semantic version.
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
