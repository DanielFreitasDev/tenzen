//! `tz restore` — restore the repository state to an oplog entry.

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz restore`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Identifier of the oplog entry to restore to.
    pub op_id: String,
}

/// Entry point for `tz restore`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz restore")
}
