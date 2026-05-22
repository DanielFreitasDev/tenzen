//! `tz file` — file-scoped operations.

use std::path::PathBuf;

use clap::Subcommand;
use miette::Result;

/// Subcommands accepted under `tz file`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Restore a file from the index or a specific commit (not implemented yet).
    Restore {
        /// Path of the file to restore.
        path: PathBuf,
        /// Restore from this revision instead of the index.
        #[arg(long)]
        from: Option<String>,
    },
}

/// Entry point for `tz file`.
// Stub: `tz file restore` is still planned and deliberately returns a
// clear not-implemented diagnostic instead of pretending to restore data.
#[allow(clippy::needless_pass_by_value)]
pub fn run(action: Action) -> Result<()> {
    let command = match action {
        Action::Restore { .. } => "tz file restore",
    };
    crate::error::not_implemented(command)
}
