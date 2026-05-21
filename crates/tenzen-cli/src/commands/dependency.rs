//! `tz dependency` — versioned dependencies (replacement for submodules).

use std::path::PathBuf;

use clap::Subcommand;
use miette::Result;

/// Subcommands accepted under `tz dependency`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Add a new versioned dependency.
    Add {
        /// Local path where the dependency should live.
        path: PathBuf,
        /// URL of the dependency's repository.
        url: String,
        /// Reference (tag, branch, or commit) to pin.
        #[arg(long)]
        r#ref: Option<String>,
    },
    /// Update dependencies to the latest matching versions.
    Update,
    /// Regenerate the deterministic `tenzen.lock` file.
    Lock,
}

/// Entry point for `tz dependency`.
// Phase 0 stub: real implementation in Phase 7 will consume `action`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(action: Action) -> Result<()> {
    let command = match action {
        Action::Add { .. } => "tz dependency add",
        Action::Update => "tz dependency update",
        Action::Lock => "tz dependency lock",
    };
    crate::error::not_implemented(command)
}
