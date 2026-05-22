//! `tz sparse` — manage sparse-checkout patterns.

use clap::Subcommand;
use miette::{IntoDiagnostic, Result};
use tenzen_core::{Identity, LargePolicyConfig};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Subcommands accepted under `tz sparse`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Replace the sparse pattern list and re-materialise the working tree.
    Set {
        /// Glob patterns to include (e.g. `src/**`).
        #[arg(required = true)]
        patterns: Vec<String>,
    },
    /// Show the current sparse pattern list.
    List,
    /// Disable sparse mode (re-materialises every path in HEAD).
    Clear,
}

/// Entry point for `tz sparse`.
pub fn run(action: Action) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    match action {
        Action::Set { patterns } => set(&repo, patterns),
        Action::List => list(&repo),
        Action::Clear => set(&repo, Vec::new()),
    }
}

fn set(repo: &tenzen_core::Repository, patterns: Vec<String>) -> Result<()> {
    let mut oplog = Oplog::open(repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;

    let mut policy = LargePolicyConfig::load(repo.root()).map_err(report)?;
    policy.sparse.patterns = patterns.clone();
    policy.save(repo.root()).map_err(report)?;

    // Re-materialise the worktree under the new sparse policy by
    // re-applying the current state as a snapshot. This deletes paths
    // newly excluded and writes paths newly included; identical paths
    // are rewritten (cheap because they're identical).
    let intermediate = repo.snapshot_state().map_err(report)?;
    repo.apply_snapshot(&intermediate).map_err(report)?;

    let after = repo.snapshot_state().map_err(report)?;
    let identity = Identity::resolve_optional(repo.root()).map_err(report)?;

    let kind = if patterns.is_empty() {
        OpKind::SparseClear
    } else {
        OpKind::SparseSet {
            patterns: patterns.clone(),
        }
    };
    let description = if patterns.is_empty() {
        "cleared sparse rules".to_string()
    } else {
        format!("set {} sparse pattern(s)", patterns.len())
    };
    oplog
        .record(kind, description, identity.as_ref(), before, after)
        .map_err(report)?;

    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct SetPayload<'a> {
            patterns: &'a [String],
            cleared: bool,
        }
        crate::output::emit_data(
            "tz sparse",
            &SetPayload {
                patterns: &patterns,
                cleared: patterns.is_empty(),
            },
        );
        return Ok(());
    }
    if patterns.is_empty() {
        println!("Sparse mode disabled (all paths materialised).");
    } else {
        println!("Sparse patterns updated ({}):", patterns.len());
        for p in &patterns {
            println!("  {p}");
        }
    }
    Ok(())
}

fn list(repo: &tenzen_core::Repository) -> Result<()> {
    let policy = LargePolicyConfig::load(repo.root()).map_err(report)?;
    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct ListPayload<'a> {
            patterns: &'a [String],
        }
        crate::output::emit_data(
            "tz sparse",
            &ListPayload {
                patterns: &policy.sparse.patterns,
            },
        );
        return Ok(());
    }
    if policy.sparse.patterns.is_empty() {
        println!("Sparse mode is off (no patterns configured).");
        return Ok(());
    }
    println!("Sparse patterns ({}):", policy.sparse.patterns.len());
    for p in &policy.sparse.patterns {
        println!("  {p}");
    }
    Ok(())
}
