//! `tz unstage` — remove paths from the stage.

use std::path::{Path, PathBuf};

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_core::Identity;
use tenzen_oplog::{OpKind, Oplog};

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

    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;
    let report_out = repo.unstage(&refs).map_err(report)?;
    let after = repo.snapshot_state().map_err(report)?;

    let paths: Vec<String> = report_out
        .removed
        .iter()
        .map(|p| p.as_str().to_string())
        .collect();
    if !paths.is_empty() {
        let description = format!("unstaged {} path(s)", paths.len());
        let identity = Identity::resolve_optional(repo.root()).map_err(report)?;
        oplog
            .record(
                OpKind::Unstage {
                    paths: paths.clone(),
                },
                description,
                identity.as_ref(),
                before,
                after,
            )
            .map_err(report)?;
    }

    if crate::output::is_json() {
        crate::output::emit_data("tz unstage", &report_out);
    } else {
        for path in &report_out.removed {
            println!("removed: {}", path.as_str());
        }
        for path in &report_out.not_in_index {
            eprintln!("not in index: {}", path.as_str());
        }
    }
    Ok(())
}
