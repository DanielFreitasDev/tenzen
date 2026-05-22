//! `tz commit` — create a commit, or undo the last one with `tz commit undo`.

use clap::{Args as ClapArgs, Subcommand};
use miette::{miette, IntoDiagnostic, Result};
use tenzen_core::{Identity, Index};
use tenzen_oplog::{OpKind, Oplog, RebaseRewrite};

use crate::commands::open_writable;
use crate::error::report;

/// Arguments accepted by `tz commit`.
#[derive(ClapArgs, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Args {
    /// Commit message.
    #[arg(short, long)]
    pub message: Option<String>,

    /// Skip the staging step and commit all modified tracked files (not implemented yet).
    #[arg(short, long)]
    pub all: bool,

    /// Amend HEAD instead of creating a new commit. The change-id is
    /// preserved so any descendants tracked by change-id continue to
    /// resolve; descendants of the old commit are auto-rebased onto
    /// the new one.
    #[arg(long)]
    pub amend: bool,

    /// Subcommand of `tz commit` (currently only `undo`).
    #[command(subcommand)]
    pub action: Option<Action>,
}

/// Subcommands accepted under `tz commit`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Safely undo the last commit (not implemented yet; use `tz undo`).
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

    if args.amend {
        return run_amend(args);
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

    // Warn if conflicts are still in the index. The commit will succeed
    // and embed a `Tenzen-Conflicts:` trailer in the message, but the
    // user should know they shipped a half-resolved state.
    let index_pre = Index::load(repo.root()).map_err(report)?;
    if index_pre.has_conflicts() {
        let count = index_pre.conflicts.len();
        eprintln!("warning: committing with {count} unresolved conflict(s)");
    }
    let was_merge_in_progress = repo.read_merge_head().map_err(report)?.is_some();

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
    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct CommitPayload {
            branch: String,
            oid: String,
            subject: String,
            merge: bool,
        }
        crate::output::emit_data(
            "tz commit",
            &CommitPayload {
                branch: branch_label,
                oid: oid.to_hex(),
                subject: first_line,
                merge: was_merge_in_progress,
            },
        );
    } else {
        println!("[{branch_label} {oid}] {first_line}");
        if was_merge_in_progress {
            println!("Merge commit created.");
        }
    }
    Ok(())
}

fn short_oid(oid: tenzen_core::ObjectId) -> String {
    let hex = oid.to_hex();
    hex[..7].to_string()
}

fn run_amend(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let identity = Identity::resolve(repo.root()).map_err(report)?;

    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;
    let report_amend = repo
        .commit_amend(args.message.as_deref(), &identity)
        .map_err(report)?;
    let after = repo.snapshot_state().map_err(report)?;

    let amend_desc = format!(
        "amend {} -> {}",
        short_oid(report_amend.old_oid),
        short_oid(report_amend.new_oid)
    );
    oplog
        .record(
            OpKind::CommitAmend {
                old_oid: report_amend.old_oid,
                new_oid: report_amend.new_oid,
                change_id: report_amend.change_id,
            },
            amend_desc,
            Some(&identity),
            before.clone(),
            after.clone(),
        )
        .map_err(report)?;

    if !report_amend.descendant_rewrites.is_empty() {
        let rewrites: Vec<RebaseRewrite> = report_amend
            .descendant_rewrites
            .iter()
            .map(|r| RebaseRewrite {
                old: r.old,
                new: r.new,
                // After an amend the change-id of every descendant is
                // inherited from its rewritten counterpart. Look it up
                // from the freshly-rewritten commit.
                change_id: lookup_change_id_of(&repo, r.new).unwrap_or(report_amend.change_id),
            })
            .collect();
        let n = rewrites.len();
        let rebase_desc = format!(
            "rebased {n} descendant{} after amend",
            if n == 1 { "" } else { "s" }
        );
        oplog
            .record(
                OpKind::Rebase { rewrites },
                rebase_desc,
                Some(&identity),
                before,
                after,
            )
            .map_err(report)?;
    }

    if crate::output::is_json() {
        crate::output::emit_data("tz commit", &report_amend);
    } else {
        println!(
            "Amended {} -> {} ({} descendant rewrite{})",
            short_oid(report_amend.old_oid),
            short_oid(report_amend.new_oid),
            report_amend.descendant_rewrites.len(),
            if report_amend.descendant_rewrites.len() == 1 {
                ""
            } else {
                "s"
            }
        );
    }
    Ok(())
}

fn lookup_change_id_of(
    repo: &tenzen_core::Repository,
    oid: tenzen_core::ObjectId,
) -> Option<tenzen_core::ObjectId> {
    if let Ok(tenzen_core::Object::Commit(c)) = repo.store().read(oid) {
        c.change_id
    } else {
        None
    }
}
