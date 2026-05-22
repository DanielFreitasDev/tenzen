//! `tz oplog` — show the operation log.

use std::collections::HashSet;

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Arguments accepted by `tz oplog`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Open the operation-log TUI instead of printing.
    #[arg(long)]
    pub ui: bool,

    /// Limit the number of entries shown.
    #[arg(short = 'n', long)]
    pub limit: Option<usize>,
}

/// Entry point for `tz oplog`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    if args.ui {
        return crate::error::not_implemented("tz oplog --ui");
    }

    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let oplog = Oplog::open(&repo).map_err(report)?;
    let entries = oplog.list().map_err(report)?;
    if entries.is_empty() {
        println!("no operations yet");
        return Ok(());
    }

    let active: HashSet<_> = oplog.active().iter().cloned().collect();

    // Newest first; clap's `-n` caps the output.
    let limit = args.limit.unwrap_or(usize::MAX);
    let printed: Vec<_> = entries.iter().rev().take(limit).collect();
    let id_width = printed
        .iter()
        .map(|e| e.op_id.as_str().len())
        .max()
        .unwrap_or(0);

    for entry in printed {
        let marker = if entry.kind.is_mutation() && !active.contains(&entry.op_id) {
            "(undone)"
        } else {
            ""
        };
        let kind_label = kind_label(&entry.kind);
        println!(
            "{:width$}  {:<14}  {}  {}",
            entry.op_id.as_str(),
            kind_label,
            entry.description,
            marker,
            width = id_width,
        );
    }
    Ok(())
}

fn kind_label(kind: &OpKind) -> &'static str {
    match kind {
        OpKind::Stage { .. } => "stage",
        OpKind::Unstage { .. } => "unstage",
        OpKind::Commit { .. } => "commit",
        OpKind::BranchCreate { .. } => "branch-create",
        OpKind::BranchSwitch { .. } => "branch-switch",
        OpKind::BranchDelete { .. } => "branch-delete",
        OpKind::Undo { .. } => "undo",
        OpKind::Redo { .. } => "redo",
        OpKind::Restore { .. } => "restore",
        OpKind::Merge { .. } => "merge",
        OpKind::Resolve { .. } => "resolve",
        OpKind::Clone { .. } => "clone",
        OpKind::Fetch { .. } => "fetch",
        OpKind::Sync { .. } => "sync",
        OpKind::LargeTrack { .. } => "large-track",
        OpKind::SparseSet { .. } => "sparse-set",
        OpKind::SparseClear => "sparse-clear",
        OpKind::MaintenanceRun { .. } => "maintenance",
        OpKind::ConfigSigningToggled { .. } => "config-signing-toggled",
        OpKind::DependencyAdd { .. } => "dependency-add",
        OpKind::DependencyUpdate { .. } => "dependency-update",
        OpKind::DependencyLock => "dependency-lock",
    }
}
