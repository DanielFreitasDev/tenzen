//! `tz merge` — merge a branch into the current branch.

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz merge`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Branch to merge into the current one.
    pub branch: String,
}

/// Entry point for `tz merge`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz merge")
}
