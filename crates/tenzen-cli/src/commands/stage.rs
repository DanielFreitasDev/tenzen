//! `tz stage` — add paths to the stage.

use std::path::{Path, PathBuf};

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};

use crate::commands::open_writable;
use crate::error::report;

/// Arguments accepted by `tz stage`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Paths to stage.
    #[arg(required = true)]
    pub paths: Vec<PathBuf>,
}

/// Entry point for `tz stage`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let refs: Vec<&Path> = args.paths.iter().map(PathBuf::as_path).collect();
    let report_out = repo.stage(&refs).map_err(report)?;
    for path in &report_out.staged {
        println!("staged: {}", path.as_str());
    }
    for (path, reason) in &report_out.skipped {
        eprintln!("skipped: {} ({reason:?})", path.as_str());
    }
    Ok(())
}
