//! `tz unstage` — remove paths from the stage.

use std::path::{Path, PathBuf};

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};

use crate::commands::open_writable;
use crate::error::report;

/// Arguments accepted by `tz unstage`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Paths to unstage.
    #[arg(required = true)]
    pub paths: Vec<PathBuf>,
}

/// Entry point for `tz unstage`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let refs: Vec<&Path> = args.paths.iter().map(PathBuf::as_path).collect();
    let report_out = repo.unstage(&refs).map_err(report)?;
    for path in &report_out.removed {
        println!("removed: {}", path.as_str());
    }
    for path in &report_out.not_in_index {
        eprintln!("not in index: {}", path.as_str());
    }
    Ok(())
}
