//! `tz push` — write the local branch back to a Git remote.

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_core::Identity;
use tenzen_net::{PushOutcome, PushReport};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::{report, RemoteNotFoundWithSuggestion};

/// Arguments accepted by `tz push`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Remote name to push to (defaults to `"origin"`).
    #[arg(long, default_value = "origin")]
    pub remote: String,
    /// Branch to push. Defaults to the currently checked-out branch.
    #[arg(long)]
    pub branch: Option<String>,
    /// Overwrite the remote ref even when the push is not a strict
    /// fast-forward.
    #[arg(long)]
    pub force: bool,
}

/// Entry point for `tz push`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;
    let push_report =
        tenzen_net::push(&repo, &args.remote, args.branch.as_deref(), args.force)
            .map_err(|e| remote_lookup_error(&repo, &args.remote, e))?;
    let after = repo.snapshot_state().map_err(report)?;

    // Only record an oplog entry for actual pushes.
    if matches!(
        push_report.outcome,
        PushOutcome::Updated(_) | PushOutcome::AlreadyUpToDate
    ) {
        let identity = Identity::resolve(repo.root()).ok();
        let update = match &push_report.outcome {
            PushOutcome::Updated(bu) => Some(bu.clone()),
            _ => None,
        };
        let description = describe(&push_report);
        oplog
            .record(
                OpKind::Push {
                    remote: push_report.remote.clone(),
                    branch: push_report.branch.clone(),
                    oid: push_report.local_oid,
                    update,
                },
                description,
                identity.as_ref(),
                before,
                after,
            )
            .map_err(report)?;
    }

    if crate::output::is_json() {
        crate::output::emit_data("tz push", &push_report);
    } else {
        println!("{}", describe(&push_report));
    }
    Ok(())
}

fn describe(report: &PushReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    match &report.outcome {
        PushOutcome::AlreadyUpToDate => {
            let _ = write!(
                out,
                "Push {}/{}: already up-to-date",
                report.remote, report.branch
            );
        }
        PushOutcome::Updated(bu) => {
            let _ = write!(
                out,
                "Pushed {}/{} {} -> {} ({} objects)",
                report.remote,
                report.branch,
                short_oid(&bu.from.to_hex()),
                short_oid(&bu.to.to_hex()),
                report.objects_written
            );
        }
        PushOutcome::NonFastForward {
            branch,
            remote_git_oid,
        } => {
            let _ = write!(
                out,
                "Push refused: {branch} is not a fast-forward of {} (use --force to overwrite)",
                short_oid(remote_git_oid)
            );
        }
    }
    out
}

fn short_oid(hex: &str) -> &str {
    &hex[..hex.len().min(7)]
}

fn remote_lookup_error(
    repo: &tenzen_core::Repository,
    name: &str,
    err: tenzen_core::TenzenError,
) -> miette::Report {
    let tenzen_core::TenzenError::RemoteNotFound { name: requested } = err else {
        return report(err);
    };
    let _ = name;
    let candidates = tenzen_core::RepoConfig::load(repo.root())
        .ok()
        .into_iter()
        .flat_map(|cfg| cfg.remotes.into_keys())
        .collect::<Vec<_>>();
    match crate::suggest::nearest(&requested, candidates, 2) {
        Some(suggestion) => RemoteNotFoundWithSuggestion {
            name: requested,
            suggestion,
        }
        .into(),
        None => report(tenzen_core::TenzenError::RemoteNotFound { name: requested }),
    }
}
