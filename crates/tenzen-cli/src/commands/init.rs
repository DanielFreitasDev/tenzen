//! `tz init` — create a new Tenzen repository.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use miette::Result;
use tenzen_core::Repository;

use crate::error::report;

/// Arguments accepted by `tz init`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Directory in which to initialise the repository.
    #[arg(default_value = ".")]
    pub path: PathBuf,
}

/// Entry point for `tz init`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let repo = Repository::init(&args.path).map_err(report)?;
    println!(
        "Initialized empty Tenzen repository in {}",
        repo.tenzen_dir().display()
    );
    Ok(())
}
