//! `tenzen-net` — Git-compatible sync protocol and transport.
//!
//! Phase 0 only exposes a `version()` helper. Clone, fetch, and push
//! over the Git protocol arrive in Phase 5.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub use tenzen_core::TenzenError as Error;

/// Returns the `tenzen-net` crate's semantic version.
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
