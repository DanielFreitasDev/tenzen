//! `tz oplog` — show the operation log.

use std::collections::HashSet;

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::{report, InteractiveOnly};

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
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    if args.ui {
        if crate::output::is_json() {
            return Err(InteractiveOnly {
                command: "tz oplog",
            }
            .into());
        }
        return tenzen_tui::run_oplog(&repo);
    }
    let oplog = Oplog::open(&repo).map_err(report)?;
    let entries = oplog.list().map_err(report)?;
    let active: HashSet<_> = oplog.active().iter().cloned().collect();
    let limit = args.limit.unwrap_or(usize::MAX);

    if crate::output::is_json() {
        let payload_entries: Vec<JsonEntry> = entries
            .iter()
            .rev()
            .take(limit)
            .map(|e| JsonEntry {
                op_id: e.op_id.as_str().to_string(),
                kind: kind_label(&e.kind),
                description: e.description.clone(),
                undone: e.kind.is_mutation() && !active.contains(&e.op_id),
            })
            .collect();
        crate::output::emit_data(
            "tz oplog",
            &OplogPayload {
                entries: payload_entries,
            },
        );
        return Ok(());
    }

    if entries.is_empty() {
        println!("no operations yet");
        return Ok(());
    }

    // Newest first; clap's `-n` caps the output.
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

#[derive(serde::Serialize)]
struct JsonEntry {
    op_id: String,
    kind: &'static str,
    description: String,
    undone: bool,
}

#[derive(serde::Serialize)]
struct OplogPayload {
    entries: Vec<JsonEntry>,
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
        OpKind::Push { .. } => "push",
        OpKind::CommitAmend { .. } => "commit-amend",
        OpKind::Rebase { .. } => "rebase",
    }
}
