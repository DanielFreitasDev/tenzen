//! `tenzen-storage` — storage backend, packfiles, and the large-file store.
//!
//! Phase 0 only exposes a `version()` helper. The real backend arrives
//! in Phase 1 (object store) and Phase 6 (large-file store).

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub use tenzen_core::TenzenError as Error;

/// Returns the `tenzen-storage` crate's semantic version.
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
