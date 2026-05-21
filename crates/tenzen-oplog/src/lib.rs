//! `tenzen-oplog` — operation log and universal undo/redo.
//!
//! Phase 0 only exposes a `version()` helper. The append-only operation
//! log and the `undo`/`redo`/`restore` machinery arrive in Phase 3.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub use tenzen_core::TenzenError as Error;

/// Returns the `tenzen-oplog` crate's semantic version.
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
