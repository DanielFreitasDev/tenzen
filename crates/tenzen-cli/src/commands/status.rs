//! `tz status` — show working-tree and stage status.

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz status`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Open the interactive status TUI instead of printing.
    #[arg(long)]
    pub ui: bool,
}

/// Entry point for `tz status`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz status")
}
