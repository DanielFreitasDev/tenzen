//! `tenzen-core` — repository model, refs, and index.
//!
//! Phase 0 only exposes the error skeleton and a `version()` helper.
//! Subsequent phases will add the object model, the index, and the
//! public repository API described in `tenzen.md`.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod config;
mod dependencies;
mod diff;
mod error;
mod git_compat;
mod hash;
mod identity;
mod index;
mod io_ctx;
mod large_policy;
mod large_store;
mod merge;
mod object;
mod refs;
mod repo;
mod signing;
mod snapshot;
mod store;

pub use config::{RemoteEntry, RepoConfig, SigningConfig};
pub use dependencies::{
    DependencyEntry, DependencyLock, DependencyManifest, LockedDependency, DEPENDENCIES_VERSION,
};
pub use diff::{TreeChange, TreeChangeKind, WorktreeChange};
pub use error::{Result, TenzenError};
pub use git_compat::{GitHeadSummary, GitRepoView};
pub use hash::{Hasher, ObjectId};
pub use identity::{Identity, ENV_AUTHOR_EMAIL, ENV_AUTHOR_NAME};
pub use index::{ConflictEntry, ConflictSide, Index, IndexEntry, INDEX_VERSION};
pub use large_policy::{
    CompiledLargePolicy, LargePolicyConfig, LargeRules, SparseRules, LARGE_POLICY_VERSION,
};
pub use large_store::{LargeFileStore, LargeOidIter};
pub use merge::{MergeKind, MergeReport, ResolveReport};
pub use object::{
    is_large_pointer, Blob, Commit, CommitAuthor, LargePointer, Object, ObjectKind, Tree,
    TreeEntry, TreeEntryMode, LARGE_POINTER_MAGIC,
};
pub use refs::{Branch, HeadState, RefStore};
pub use repo::{
    DiscoverResult, HistoryWalker, MaintenanceReport, RepoPath, Repository, SkipReason,
    StageReport, StatusReport, SwitchReport, UnstageReport,
};
pub use snapshot::{ApplyReport, HeadSnapshot, RefSnapshot};
pub use store::{LooseOidIter, ObjectStore};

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
