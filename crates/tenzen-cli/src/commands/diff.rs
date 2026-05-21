//! `tz diff` — show changes between commits, trees, or the working tree.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz diff`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Show the diff of the stage against HEAD.
    #[arg(long)]
    pub staged: bool,

    /// Open the diff TUI instead of printing.
    #[arg(long)]
    pub ui: bool,

    /// Limit the diff to these paths.
    pub paths: Vec<PathBuf>,
}

/// Entry point for `tz diff`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz diff")
}
