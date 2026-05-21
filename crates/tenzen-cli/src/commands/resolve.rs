//! `tz resolve` — mark a conflicted path as resolved.
//!
//! Phase 4 supports the `editor` (default) tool only: the user edits the
//! file by hand (removing conflict markers) and then runs `tz resolve
//! <path>` to re-stage it. The `tui` tool is part of Phase 8 and
//! currently returns [`crate::error::NotImplemented`].

use std::path::PathBuf;

use clap::{Args as ClapArgs, ValueEnum};
use miette::{IntoDiagnostic, Result};
use tenzen_core::Identity;
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Resolver tool selection.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Tool {
    /// Use the built-in three-way TUI resolver (Phase 8).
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
    if matches!(args.tool, Tool::Tui) {
        return crate::error::not_implemented("tz resolve --tool tui");
    }
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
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
    if result.remaining == 0 {
        println!("Resolved {}. No conflicts remaining.", result.path);
    } else {
        println!(
            "Resolved {}. {} conflict(s) remaining.",
            result.path, result.remaining
        );
    }
    Ok(())
}
