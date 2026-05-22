//! Per-subcommand handlers for the `tz` CLI.
//!
//! Each module owns:
//! * a `clap`-derive `Args` (and/or `Action` enum) describing its argv shape, and
//! * a `run(...)` function returning [`miette::Result`].

use std::path::Path;

use miette::Result;
use tenzen_core::{DiscoverResult, Repository};

use crate::error::{report, GitRepoReadOnly};

/// Discovers a Tenzen repository writable from `start`. Returns:
/// - the `Repository` if a `.tenzen/` was found,
/// - [`GitRepoReadOnly`] if only a `.git/` was found,
/// - the appropriate `RepoNotFoundDiag` if neither was found.
pub(crate) fn open_writable(start: &Path) -> Result<Repository> {
    match Repository::discover(start).map_err(report)? {
        DiscoverResult::Tenzen(repo) => Ok(repo),
        DiscoverResult::GitFallback { path } => Err(GitRepoReadOnly { path }.into()),
    }
}

pub mod branch;
pub mod clone;
pub mod commit;
pub mod config;
pub mod conflicts;
pub mod dependency;
pub mod diff;
pub mod file;
pub mod history;
pub mod init;
pub mod large;
pub mod maintenance;
pub mod merge;
pub mod oplog;
pub mod redo;
pub mod resolve;
pub mod restore;
pub mod sparse;
pub mod stage;
pub mod status;
pub mod sync;
pub mod ui;
pub mod undo;
pub mod unstage;
