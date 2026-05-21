//! `tz branch` — branch management.

use clap::Subcommand;
use miette::Result;

/// Subcommands accepted under `tz branch`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// List branches.
    List,
    /// Create a new branch.
    Create {
        /// Name of the branch to create.
        name: String,
    },
    /// Switch to a branch (never changes file content).
    Switch {
        /// Name of the branch to switch to.
        name: String,
    },
    /// Delete a branch.
    Delete {
        /// Name of the branch to delete.
        name: String,
        /// Force deletion even when the branch is not fully merged.
        #[arg(short, long)]
        force: bool,
    },
}

/// Entry point for `tz branch`.
// Phase 0 stub: real implementation in Phase 2 will consume `action`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(action: Action) -> Result<()> {
    let command = match action {
        Action::List => "tz branch list",
        Action::Create { .. } => "tz branch create",
        Action::Switch { .. } => "tz branch switch",
        Action::Delete { .. } => "tz branch delete",
    };
    crate::error::not_implemented(command)
}
