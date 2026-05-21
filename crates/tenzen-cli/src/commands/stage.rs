//! `tz stage` — add paths to the stage.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz stage`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Paths to stage.
    #[arg(required = true)]
    pub paths: Vec<PathBuf>,
}

/// Entry point for `tz stage`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz stage")
}
