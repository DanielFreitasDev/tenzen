//! `tenzen-tui` — terminal user interface for Tenzen (ratatui-based).
//!
//! Phase 8 ships five visual screens — diff viewer, history graph,
//! conflict resolver, interactive status, and operation log — plus a
//! menu launcher exposed via `tz ui`. The CLI dispatches into the
//! `run_*` functions below; everything else is internal.
//!
//! Tests live in-crate using `ratatui::backend::TestBackend`.
//! Subprocess integration tests of `tz <foo> --ui` are intentionally
//! absent — driving raw-mode + crossterm event reads from `assert_cmd`
//! is not reliable.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub use tenzen_core::TenzenError as Error;

mod app;
mod graph;
mod highlight;
mod screens;
mod terminal;
mod theme;
mod widgets;
mod wordy;

use std::path::{Path, PathBuf};

use tenzen_core::Repository;

/// Returns the `tenzen-tui` crate's semantic version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Opens the `tz ui` hub menu and lets the user pick a sub-screen.
pub fn run_launcher(repo: &Repository) -> miette::Result<()> {
    screens::launcher::run(repo)
}

/// Opens the diff viewer.
///
/// `staged = true` diffs the index against HEAD; otherwise the working
/// tree against the index. `paths` filters the file list (empty = all).
pub fn run_diff(repo: &Repository, staged: bool, paths: &[PathBuf]) -> miette::Result<()> {
    screens::diff::run(repo, staged, paths)
}

/// Opens the interactive status TUI.
pub fn run_status(repo: &Repository) -> miette::Result<()> {
    screens::status::run(repo)
}

/// Opens the history TUI (commit list + graph + detail panel).
pub fn run_history(repo: &Repository) -> miette::Result<()> {
    screens::history::run(repo)
}

/// Opens the operation-log TUI.
pub fn run_oplog(repo: &Repository) -> miette::Result<()> {
    screens::oplog::run(repo)
}

/// Opens the three-way conflict resolver for `path`.
pub fn run_resolve(repo: &Repository, path: &Path) -> miette::Result<()> {
    screens::conflicts::run(repo, path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_non_empty() {
        assert!(!super::version().is_empty());
    }
}
