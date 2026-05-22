//! `tenzen-net` — Git-compatible sync protocol and transport.
//!
//! Phase 5 delivers `clone` and `sync` against local-filesystem Git
//! repositories (paths and `file://` URLs). All other URL schemes parse
//! but error with [`tenzen_core::TenzenError::NetworkUnsupportedScheme`]
//! on use; HTTPS/SSH transport lands in a follow-up phase by enabling
//! `gix`'s `blocking-network-client` family of features.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod clone;
mod fetch;
mod remote;
mod sync;
mod translate;
mod url;

pub use clone::{clone_local, clone_local_at_ref, CloneAtRefReport, CloneReport};
pub use fetch::{fetch, FetchReport};
pub use sync::{sync, SyncOutcome, SyncReport};
pub use tenzen_core::TenzenError as Error;
pub use tenzen_oplog::{BranchUpdate, RefUpdate};
pub use translate::HASH_MAP_FILE;
pub use url::{RemoteUrl, UrlScheme};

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
