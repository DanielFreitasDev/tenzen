//! `tz merge` — merge a branch into the current branch.

use std::process::ExitCode;

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_core::{Identity, MergeKind, ObjectId};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Arguments accepted by `tz merge`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Branch to merge into the current one.
    pub branch: String,
    /// Allow merging histories that share no common ancestor.
    #[arg(long)]
    pub allow_unrelated: bool,
    /// Exit with a non-zero code when the merge produced conflicts.
    /// Default is 0, since Tenzen treats conflicts as a valid state.
    #[arg(long)]
    pub exit_on_conflict: bool,
}

/// Entry point for `tz merge`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let identity = Identity::resolve(repo.root()).map_err(report)?;

    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;
    let result = repo
        .merge(&args.branch, &identity, args.allow_unrelated)
        .map_err(report)?;
    let after = repo.snapshot_state().map_err(report)?;

    let description = describe_merge(&args.branch, &result);
    oplog
        .record(
            OpKind::Merge {
                branch: args.branch.clone(),
                base: result.base,
                commit_oid: result.commit_oid,
                conflicted: matches!(result.kind, MergeKind::ThreeWayConflicted),
            },
            description,
            Some(&identity),
            before,
            after,
        )
        .map_err(report)?;

    if crate::output::is_json() {
        crate::output::emit_data("tz merge", &result);
        if args.exit_on_conflict && matches!(result.kind, MergeKind::ThreeWayConflicted) {
            return Err(miette::miette!(
                "merge left {} conflicted path(s)",
                result.conflicted_paths.len()
            ));
        }
        let _ = ExitCode::SUCCESS;
        return Ok(());
    }
    match result.kind {
        MergeKind::AlreadyUpToDate => {
            println!("Already up-to-date with {}", args.branch);
        }
        MergeKind::FastForward => {
            let oid = result.target;
            println!("Fast-forward to {}", short_oid(&oid));
        }
        MergeKind::ThreeWayClean => {
            let oid = result.commit_oid.expect("clean merge always commits");
            println!("Merge made: {} ('{}')", short_oid(&oid), args.branch);
        }
        MergeKind::ThreeWayConflicted => {
            for path in &result.conflicted_paths {
                eprintln!("CONFLICT in {path}");
            }
            eprintln!(
                "Automatic merge of {:?} failed. Use `tz resolve <path>` to mark resolved, \
                 then `tz commit`, or `tz undo` to abort.",
                args.branch,
            );
            if args.exit_on_conflict {
                // The `miette::Result` path doesn't expose ExitCode
                // directly; map to a generic error so the process exit
                // is non-zero.
                return Err(miette::miette!(
                    "merge left {} conflicted path(s)",
                    result.conflicted_paths.len()
                ));
            }
        }
        MergeKind::Unrelated => {
            // `merge` already returned an error in this case; this arm
            // is unreachable.
            unreachable!("Unrelated kind returns an error, not a report");
        }
    }
    // Drop ExitCode unused-import lint when exit_on_conflict path isn't taken.
    let _ = ExitCode::SUCCESS;
    Ok(())
}

fn describe_merge(branch: &str, report: &tenzen_core::MergeReport) -> String {
    match report.kind {
        MergeKind::AlreadyUpToDate => format!("merge {branch} (already up-to-date)"),
        MergeKind::FastForward => format!(
            "merge {branch} (fast-forward to {})",
            short_oid(&report.target)
        ),
        MergeKind::ThreeWayClean => {
            let oid = report.commit_oid.expect("clean merge has a commit");
            format!("merge {branch} -> {}", short_oid(&oid))
        }
        MergeKind::ThreeWayConflicted => format!(
            "merge {branch} ({} conflict(s))",
            report.conflicted_paths.len()
        ),
        MergeKind::Unrelated => format!("merge {branch} (unrelated)"),
    }
}

fn short_oid(oid: &ObjectId) -> String {
    let hex = oid.to_hex();
    hex[..7].to_string()
}
