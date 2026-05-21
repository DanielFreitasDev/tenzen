//! `tz file` — file-scoped operations.

use std::path::PathBuf;

use clap::Subcommand;
use miette::Result;

/// Subcommands accepted under `tz file`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Restore a file from the index or a specific commit (never switches branch).
    Restore {
        /// Path of the file to restore.
        path: PathBuf,
        /// Restore from this revision instead of the index.
        #[arg(long)]
        from: Option<String>,
    },
}

/// Entry point for `tz file`.
// Phase 0 stub: real implementation in Phase 1+ will consume `action`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(action: Action) -> Result<()> {
    let command = match action {
        Action::Restore { .. } => "tz file restore",
    };
    crate::error::not_implemented(command)
}
