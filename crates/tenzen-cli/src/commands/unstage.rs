//! `tz unstage` — remove paths from the stage.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz unstage`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Paths to unstage.
    #[arg(required = true)]
    pub paths: Vec<PathBuf>,
}

/// Entry point for `tz unstage`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz unstage")
}
