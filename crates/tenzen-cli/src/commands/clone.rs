//! `tz clone` — clone a remote repository.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use miette::Result;

/// Arguments accepted by `tz clone`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// URL of the remote repository.
    pub url: String,
    /// Destination directory (defaults to the repository name).
    pub directory: Option<PathBuf>,
}

/// Entry point for `tz clone`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz clone")
}
