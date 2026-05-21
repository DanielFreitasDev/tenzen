//! `tz commit` — create a commit, or undo the last one with `tz commit undo`.

use clap::{Args as ClapArgs, Subcommand};
use miette::Result;

/// Arguments accepted by `tz commit`.
#[derive(ClapArgs, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Args {
    /// Commit message.
    #[arg(short, long)]
    pub message: Option<String>,

    /// Skip the staging step and commit all modified tracked files.
    #[arg(short, long)]
    pub all: bool,

    /// Subcommand of `tz commit` (currently only `undo`).
    #[command(subcommand)]
    pub action: Option<Action>,
}

/// Subcommands accepted under `tz commit`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Safely undo the last commit (keeps the working-tree changes).
    Undo,
}

/// Entry point for `tz commit`.
// Phase 0 stub: real implementation in Phase 1 will consume `args`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    match args.action {
        Some(Action::Undo) => crate::error::not_implemented("tz commit undo"),
        None => crate::error::not_implemented("tz commit"),
    }
}
