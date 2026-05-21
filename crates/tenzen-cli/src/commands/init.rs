//! `tz init` — create a new Tenzen repository.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz init`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Directory in which to initialise the repository.
    #[arg(default_value = ".")]
    pub path: PathBuf,
}

/// Entry point for `tz init`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz init")
}
