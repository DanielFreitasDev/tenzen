//! `tenzen-net` — Git-compatible sync protocol and transport.
//!
//! Delivers `clone`, `fetch`, `sync`, and `push` against Git
//! repositories. Local filesystem remotes (paths and `file://` URLs)
//! are the tested baseline. HTTP/HTTPS, SSH, and `git://` are routed
//! through `gix` but remain experimental until covered by broader
//! integration tests against real remotes.
//!
//! `sync` accepts a [`SyncStrategy`] selecting between fast-forward,
//! rebase, and merge integration. `push` is the inverse of `fetch`:
//! it re-encodes Tenzen objects back into Git format and writes them
//! to the remote.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod clone;
mod fetch;
mod push;
mod remote;
mod sync;
mod translate;
mod url;

pub use clone::{clone_local, clone_local_at_ref, CloneAtRefReport, CloneReport};
pub use fetch::{fetch, FetchReport};
pub use push::{push, PushOutcome, PushReport};
pub use sync::{sync, sync_with_strategy, SyncOutcome, SyncReport, SyncStrategy};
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
