//! `tenzen-core` — repository model, refs, and index.
//!
//! Phase 0 only exposes the error skeleton and a `version()` helper.
//! Subsequent phases will add the object model, the index, and the
//! public repository API described in `tenzen.md`.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod config;
mod diff;
mod error;
mod git_compat;
mod hash;
mod identity;
mod index;
mod io_ctx;
mod merge;
mod object;
mod refs;
mod repo;
mod snapshot;
mod store;

pub use config::{RemoteEntry, RepoConfig};
pub use diff::{TreeChange, TreeChangeKind, WorktreeChange};
pub use error::{Result, TenzenError};
pub use git_compat::{GitHeadSummary, GitRepoView};
pub use hash::{Hasher, ObjectId};
pub use identity::{Identity, ENV_AUTHOR_EMAIL, ENV_AUTHOR_NAME};
pub use index::{ConflictEntry, ConflictSide, Index, IndexEntry, INDEX_VERSION};
pub use merge::{MergeKind, MergeReport, ResolveReport};
pub use object::{Blob, Commit, CommitAuthor, Object, ObjectKind, Tree, TreeEntry, TreeEntryMode};
pub use refs::{Branch, HeadState, RefStore};
pub use repo::{
    DiscoverResult, HistoryWalker, RepoPath, Repository, SkipReason, StageReport, StatusReport,
    SwitchReport, UnstageReport,
};
pub use snapshot::{ApplyReport, HeadSnapshot, RefSnapshot};
pub use store::ObjectStore;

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
