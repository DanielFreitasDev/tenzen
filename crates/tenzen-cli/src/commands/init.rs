//! `tz init` — create a new Tenzen repository.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use miette::Result;
use serde::Serialize;
use tenzen_core::Repository;

use crate::error::report;
use crate::output;

/// Arguments accepted by `tz init`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Directory in which to initialise the repository.
    #[arg(default_value = ".")]
    pub path: PathBuf,
}

#[derive(Serialize)]
struct InitPayload {
    tenzen_dir: String,
    root: String,
}

/// Entry point for `tz init`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let repo = Repository::init(&args.path).map_err(report)?;
    if output::is_json() {
        output::emit_data(
            "tz init",
            &InitPayload {
                tenzen_dir: repo.tenzen_dir().display().to_string(),
                root: repo.root().display().to_string(),
            },
        );
    } else {
        println!(
            "Initialized empty Tenzen repository in {}",
            repo.tenzen_dir().display()
        );
    }
    Ok(())
}
