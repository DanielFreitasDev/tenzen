//! `tz commit` — create a commit, or undo the last one with `tz commit undo`.

use clap::{Args as ClapArgs, Subcommand};
use miette::{miette, IntoDiagnostic, Result};
use tenzen_core::Identity;
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Arguments accepted by `tz commit`.
#[derive(ClapArgs, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Args {
    /// Commit message.
    #[arg(short, long)]
    pub message: Option<String>,

    /// Skip the staging step and commit all modified tracked files.
    #[arg(short, long)]
    pub all: bool,

    /// Subcommand of `tz commit` (currently only `undo`).
    #[command(subcommand)]
    pub action: Option<Action>,
}

/// Subcommands accepted under `tz commit`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Safely undo the last commit (keeps the working-tree changes).
    Undo,
}

/// Entry point for `tz commit`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    if let Some(Action::Undo) = &args.action {
        return crate::error::not_implemented("tz commit undo");
    }
    if args.all {
        return crate::error::not_implemented("tz commit --all");
    }

    let message = args
        .message
        .ok_or_else(|| miette!("commit message required (-m \"...\")"))?;
    if message.trim().is_empty() {
        return Err(miette!("commit message must not be empty"));
    }

    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let identity = Identity::resolve(repo.root()).map_err(report)?;

    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;
    let oid = repo.commit(&message, &identity).map_err(report)?;
    let after = repo.snapshot_state().map_err(report)?;

    let first_line = message.lines().next().unwrap_or("").to_string();
    let description = format!("commit {}: {}", short_oid(oid), first_line);
    oplog
        .record(
            OpKind::Commit {
                oid,
                message: first_line.clone(),
            },
            description,
            Some(&identity),
            before,
            after,
        )
        .map_err(report)?;

    let head = repo.refs().read_head().map_err(report)?;
    let branch_label = match head {
        tenzen_core::HeadState::Symref { branch, .. } => branch,
        tenzen_core::HeadState::Detached(_) => "HEAD".to_string(),
    };
    println!("[{branch_label} {oid}] {first_line}");
    Ok(())
}

fn short_oid(oid: tenzen_core::ObjectId) -> String {
    let hex = oid.to_hex();
    hex[..7].to_string()
}
