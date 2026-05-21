//! `tz branch` — branch management.

use clap::Subcommand;
use miette::{IntoDiagnostic, Result};
use tenzen_core::{Branch, HeadState, Identity, Object, ObjectId};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Subcommands accepted under `tz branch`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// List branches.
    List,
    /// Create a new branch.
    Create {
        /// Name of the branch to create.
        name: String,
    },
    /// Switch to a branch (never changes file content).
    Switch {
        /// Name of the branch to switch to.
        name: String,
    },
    /// Delete a branch.
    Delete {
        /// Name of the branch to delete.
        name: String,
        /// Force deletion even when the branch is not fully merged.
        #[arg(short, long)]
        force: bool,
    },
}

/// Entry point for `tz branch`.
pub fn run(action: Action) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    match action {
        Action::List => {
            let head = repo.refs().read_head().map_err(report)?;
            let current = match &head {
                HeadState::Symref { branch, .. } => Some(branch.clone()),
                HeadState::Detached(_) => None,
            };
            let branches = repo.refs().list_branches().map_err(report)?;
            if branches.is_empty() {
                println!("no branches yet");
                return Ok(());
            }
            print_branches(&branches, current.as_deref(), &repo);
        }
        Action::Create { name } => {
            let mut oplog = Oplog::open(&repo).map_err(report)?;
            let before = repo.snapshot_state().map_err(report)?;
            let oid = repo.create_branch(&name, None).map_err(report)?;
            let after = repo.snapshot_state().map_err(report)?;
            let identity = Identity::resolve_optional(repo.root()).map_err(report)?;
            oplog
                .record(
                    OpKind::BranchCreate {
                        name: name.clone(),
                        target: oid,
                    },
                    format!("created branch {name} at {}", short_oid(&oid)),
                    identity.as_ref(),
                    before,
                    after,
                )
                .map_err(report)?;
            println!("Created branch {name} at {}", short_oid(&oid));
        }
        Action::Switch { name } => {
            let head = repo.refs().read_head().map_err(report)?;
            if let HeadState::Symref { branch, .. } = &head {
                if branch == &name {
                    println!("Already on {name}");
                    return Ok(());
                }
            }
            let mut oplog = Oplog::open(&repo).map_err(report)?;
            let before = repo.snapshot_state().map_err(report)?;
            let report_out = repo.switch_branch(&name).map_err(report)?;
            let after = repo.snapshot_state().map_err(report)?;
            let from = match &report_out.previous {
                HeadState::Symref { branch, .. } => Some(branch.clone()),
                HeadState::Detached(_) => None,
            };
            let identity = Identity::resolve_optional(repo.root()).map_err(report)?;
            oplog
                .record(
                    OpKind::BranchSwitch {
                        from: from.clone(),
                        to: name.clone(),
                        target: report_out.new_head,
                    },
                    format!(
                        "switched to {name} (from {})",
                        from.as_deref().unwrap_or("<detached>")
                    ),
                    identity.as_ref(),
                    before,
                    after,
                )
                .map_err(report)?;
            println!("Switched to branch {}", report_out.new_branch);
        }
        Action::Delete { name, force } => {
            let mut oplog = Oplog::open(&repo).map_err(report)?;
            let before = repo.snapshot_state().map_err(report)?;
            let target = repo.delete_branch(&name, force).map_err(report)?;
            let after = repo.snapshot_state().map_err(report)?;
            let identity = Identity::resolve_optional(repo.root()).map_err(report)?;
            oplog
                .record(
                    OpKind::BranchDelete {
                        name: name.clone(),
                        target,
                        force,
                    },
                    format!("deleted branch {name} (was {})", short_oid(&target)),
                    identity.as_ref(),
                    before,
                    after,
                )
                .map_err(report)?;
            println!("Deleted branch {name} (was {})", short_oid(&target));
        }
    }
    Ok(())
}

fn print_branches(branches: &[Branch], current: Option<&str>, repo: &tenzen_core::Repository) {
    let name_width = branches.iter().map(|b| b.name.len()).max().unwrap_or(0);
    for branch in branches {
        let marker = if Some(branch.name.as_str()) == current {
            '*'
        } else {
            ' '
        };
        match branch.target {
            Some(oid) => {
                let summary = commit_summary(repo, oid).unwrap_or_default();
                println!(
                    "{marker} {name:width$} {oid} {summary}",
                    marker = marker,
                    name = branch.name,
                    width = name_width,
                    oid = short_oid(&oid),
                );
            }
            None => {
                println!(
                    "! {name:width$} <invalid ref>",
                    name = branch.name,
                    width = name_width,
                );
            }
        }
    }
}

fn short_oid(oid: &ObjectId) -> String {
    let hex = oid.to_hex();
    hex[..7].to_string()
}

fn commit_summary(repo: &tenzen_core::Repository, oid: ObjectId) -> Option<String> {
    match repo.store().read(oid).ok()? {
        Object::Commit(c) => {
            let line = c.message.lines().next().unwrap_or("").to_string();
            Some(line)
        }
        _ => None,
    }
}
