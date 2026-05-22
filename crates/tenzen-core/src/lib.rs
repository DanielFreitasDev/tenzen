//! `tenzen-core` — repository model, refs, index, and the public
//! [`Repository`] API consumed by `tenzen-cli`, `tenzen-tui`,
//! `tenzen-net`, and the broader ecosystem.
//!
//! # Overview
//!
//! - [`Repository`] is the orchestrating handle: open one with
//!   [`Repository::init`], [`Repository::open`], or
//!   [`Repository::discover`].
//! - Objects ([`Blob`], [`Tree`], [`Commit`]) are addressed by SHA-256
//!   [`ObjectId`]s and stored in the per-repo [`crate::ObjectStore`]
//!   ([`Repository::store`]).
//! - The staging index ([`Index`]) lives at `.tenzen/index`.
//! - Refs (HEAD + branches) are managed by [`RefStore`]
//!   ([`Repository::refs`]).
//! - Failures bubble up as [`TenzenError`]; the alias [`Result`]
//!   propagates them through the public surface.
//!
//! All `Repository::*` reports are `Serialize` so the CLI can emit a
//! JSON envelope when the user passes `--output json`.
//!
//! # Quick start
//!
//! ```no_run
//! use tenzen_core::{Identity, Repository};
//! use std::path::Path;
//!
//! # fn main() -> Result<(), tenzen_core::TenzenError> {
//! // 1. Init a fresh repo.
//! let repo = Repository::init(Path::new("/tmp/example-repo"))?;
//!
//! // 2. Write a file and stage it.
//! std::fs::write(repo.root().join("hello.txt"), "world\n")
//!     .map_err(|source| tenzen_core::TenzenError::IoAt {
//!         path: repo.root().join("hello.txt"),
//!         source,
//!     })?;
//! repo.stage(&[repo.root().join("hello.txt").as_path()])?;
//!
//! // 3. Inspect what's about to commit.
//! let status = repo.status()?;
//! assert!(!status.staged.is_empty());
//!
//! // 4. Commit. `Identity::resolve` reads `TENZEN_AUTHOR_NAME` /
//! //    `TENZEN_AUTHOR_EMAIL` (or `[user]` in `.tenzen/config`).
//! let identity = Identity::resolve(repo.root())?;
//! let _oid = repo.commit("first commit\n", &identity)?;
//! # Ok(()) }
//! ```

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
mod maintenance;
mod merge;
mod object;
mod rebase;
mod refs;
mod repo;
mod signing;
mod snapshot;
mod store;

pub use config::{RemoteEntry, RepoConfig, SigningBackend, SigningConfig};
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
pub use maintenance::{maybe_auto_run, AutoRunReason, MaintenanceState};
pub use merge::{MergeKind, MergeReport, ResolveReport};
pub use object::{
    is_large_pointer, Blob, Commit, CommitAuthor, LargePointer, Object, ObjectKind, Tree,
    TreeEntry, TreeEntryMode, LARGE_POINTER_MAGIC,
};
pub use rebase::{ReplayReport, ReplayRewrite, ReplayStep};
pub use refs::{Branch, HeadState, RefStore};
pub use repo::{
    AmendReport, DiscoverResult, HistoryWalker, MaintenanceReport, RepoPath, Repository,
    SkipReason, StageReport, StatusReport, SwitchReport, UnstageReport,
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
