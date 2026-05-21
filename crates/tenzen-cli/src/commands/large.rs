//! `tz large` — manage large-file tracking.

use clap::Subcommand;
use miette::Result;

/// Subcommands accepted under `tz large`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Add glob patterns to the large-file tracker.
    Track {
        /// Glob patterns to mark as large (e.g. `assets/*.psd`).
        #[arg(required = true)]
        patterns: Vec<String>,
    },
    /// Show the current large-file status.
    Status,
}

/// Entry point for `tz large`.
// Phase 0 stub: real implementation in Phase 6 will consume `action`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(action: Action) -> Result<()> {
    let command = match action {
        Action::Track { .. } => "tz large track",
        Action::Status => "tz large status",
    };
    crate::error::not_implemented(command)
}
