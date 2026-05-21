//! `tz history` — show commit history, or rewrite it with `tz history rewrite`.

use clap::{Args as ClapArgs, Subcommand};
use miette::Result;

/// Arguments accepted by `tz history`.
#[derive(ClapArgs, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Args {
    /// Open the interactive history TUI instead of printing.
    #[arg(long)]
    pub ui: bool,

    /// Limit the number of commits shown.
    #[arg(short = 'n', long)]
    pub limit: Option<usize>,

    /// Subcommand of `tz history` (currently only `rewrite`).
    #[command(subcommand)]
    pub action: Option<Action>,
}

/// Subcommands accepted under `tz history`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Rewrite recent history (interactive rebase, with an honest name).
    Rewrite,
}

/// Entry point for `tz history`.
// Phase 0 stub: real implementation in Phase 2 will consume `args`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    match args.action {
        Some(Action::Rewrite) => crate::error::not_implemented("tz history rewrite"),
        None => crate::error::not_implemented("tz history"),
    }
}
