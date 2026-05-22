//! `tz resolve` — mark a conflicted path as resolved.
//!
//! Two tools are available: the default `editor` flow (the user edits
//! the file by hand and runs `tz resolve <path>` to re-stage it) and
//! the Phase 8 `tui` flow that drives the three-way conflict resolver.

use std::path::PathBuf;

use clap::{Args as ClapArgs, ValueEnum};
use miette::{IntoDiagnostic, Result};
use tenzen_core::Identity;
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::{report, InteractiveOnly};

/// Resolver tool selection.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Tool {
    /// Use the built-in three-way TUI resolver.
    Tui,
    /// Mark the path resolved from its current working-tree content.
    Editor,
}

/// Arguments accepted by `tz resolve`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Path of the file to mark resolved.
    pub path: PathBuf,
    /// Tool to use for resolution.
    #[arg(long, value_enum, default_value_t = Tool::Editor)]
    pub tool: Tool,
}

/// Entry point for `tz resolve`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    if matches!(args.tool, Tool::Tui) {
        if crate::output::is_json() {
            return Err(InteractiveOnly {
                command: "tz resolve",
            }
            .into());
        }
        return tenzen_tui::run_resolve(&repo, &args.path);
    }
    let identity = Identity::resolve_optional(repo.root()).map_err(report)?;
    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;
    let result = repo.mark_resolved(&args.path).map_err(report)?;
    let after = repo.snapshot_state().map_err(report)?;
    oplog
        .record(
            OpKind::Resolve {
                path: result.path.clone(),
            },
            format!("resolved {}", result.path),
            identity.as_ref(),
            before,
            after,
        )
        .map_err(report)?;
    if crate::output::is_json() {
        crate::output::emit_data("tz resolve", &result);
    } else if result.remaining == 0 {
        println!("Resolved {}. No conflicts remaining.", result.path);
    } else {
        println!(
            "Resolved {}. {} conflict(s) remaining.",
            result.path, result.remaining
        );
    }
    Ok(())
}
