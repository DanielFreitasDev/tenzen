//! `tz oplog` — show the operation log.

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz oplog`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Open the operation-log TUI instead of printing.
    #[arg(long)]
    pub ui: bool,

    /// Limit the number of entries shown.
    #[arg(short = 'n', long)]
    pub limit: Option<usize>,
}

/// Entry point for `tz oplog`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz oplog")
}
