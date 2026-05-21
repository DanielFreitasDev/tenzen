//! `tz sync` — fetch, rebase/merge, push.

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz sync`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Fetch only; do not integrate or push.
    #[arg(long)]
    pub fetch_only: bool,
}

/// Entry point for `tz sync`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz sync")
}
