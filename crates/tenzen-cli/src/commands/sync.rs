//! `tz sync` — fetch, optionally integrate via fast-forward / rebase / merge.

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_core::Identity;
use tenzen_net::{SyncOutcome, SyncReport, SyncStrategy};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::{report, RemoteNotFoundWithSuggestion};

/// Arguments accepted by `tz sync`.
#[derive(ClapArgs, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct Args {
    /// Fetch only; do not integrate.
    #[arg(long)]
    pub fetch_only: bool,
    /// Remote name to sync with (defaults to `"origin"`).
    #[arg(long, default_value = "origin")]
    pub remote: String,
    /// Integrate via rebase when histories diverge (default).
    #[arg(long, conflicts_with_all = ["merge", "fast_forward_only"])]
    pub rebase: bool,
    /// Integrate via merge commit when histories diverge.
    #[arg(long, conflicts_with_all = ["rebase", "fast_forward_only"])]
    pub merge: bool,
    /// Refuse to integrate unless local is a strict ancestor of remote.
    #[arg(long = "ff-only", conflicts_with_all = ["rebase", "merge"])]
    pub fast_forward_only: bool,
}

impl Args {
    fn strategy(&self) -> SyncStrategy {
        if self.merge {
            SyncStrategy::Merge
        } else if self.fast_forward_only {
            SyncStrategy::FastForward
        } else {
            // Default and explicit --rebase.
            SyncStrategy::Rebase
        }
    }
}

/// Entry point for `tz sync`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;
    let strategy = args.strategy();
    let sync_report =
        tenzen_net::sync_with_strategy(&repo, &args.remote, args.fetch_only, strategy)
            .map_err(|e| remote_lookup_error(&repo, &args.remote, e))?;
    let after = repo.snapshot_state().map_err(report)?;

    let identity = Identity::resolve(repo.root()).ok();
    let description = describe(&args.remote, &sync_report);

    // First, the fetch entry (captures the ref updates).
    if !sync_report.fetch.ref_updates.is_empty()
        || matches!(
            sync_report.outcome,
            SyncOutcome::FetchOnly | SyncOutcome::AlreadyUpToDate
        )
    {
        let fetch_desc = format!(
            "fetch {} ({} ref update{})",
            args.remote,
            sync_report.fetch.ref_updates.len(),
            if sync_report.fetch.ref_updates.len() == 1 {
                ""
            } else {
                "s"
            },
        );
        oplog
            .record(
                OpKind::Fetch {
                    remote: args.remote.clone(),
                    ref_updates: sync_report.fetch.ref_updates.clone(),
                },
                fetch_desc,
                identity.as_ref(),
                before.clone(),
                after.clone(),
            )
            .map_err(report)?;
    }

    // If integration ran, log a Sync entry too.
    let fast_forwarded = match &sync_report.outcome {
        SyncOutcome::FetchOnly
        | SyncOutcome::AlreadyUpToDate
        | SyncOutcome::Rebased { .. }
        | SyncOutcome::Merged { .. }
        | SyncOutcome::Conflicted { .. } => None,
        SyncOutcome::FastForwarded(bu) => Some(bu.clone()),
    };
    let needs_sync_entry = !matches!(sync_report.outcome, SyncOutcome::FetchOnly);
    if needs_sync_entry {
        oplog
            .record(
                OpKind::Sync {
                    remote: args.remote.clone(),
                    fast_forwarded: fast_forwarded.clone(),
                },
                description.clone(),
                identity.as_ref(),
                before,
                after,
            )
            .map_err(report)?;
    }

    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct SyncPayload<'a> {
            remote: &'a str,
            fetch_only: bool,
            fetch: &'a tenzen_net::FetchReport,
            outcome: &'a tenzen_net::SyncOutcome,
        }
        crate::output::emit_data(
            "tz sync",
            &SyncPayload {
                remote: &args.remote,
                fetch_only: args.fetch_only,
                fetch: &sync_report.fetch,
                outcome: &sync_report.outcome,
            },
        );
    } else {
        println!("{description}");
    }
    Ok(())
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

fn describe(remote: &str, report: &SyncReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let ref_updates = &report.fetch.ref_updates;
    if ref_updates.is_empty() {
        let _ = write!(out, "Fetch from {remote}: up to date");
    } else {
        let _ = write!(
            out,
            "Fetched {} ref update{} from {remote}:",
            ref_updates.len(),
            if ref_updates.len() == 1 { "" } else { "s" },
        );
        for u in ref_updates {
            match &u.from {
                Some(from) => {
                    let _ = write!(
                        out,
                        "\n  {}: {} -> {}",
                        u.branch,
                        short_oid(&from.to_hex()),
                        short_oid(&u.to.to_hex())
                    );
                }
                None => {
                    let _ = write!(
                        out,
                        "\n  {}: new -> {}",
                        u.branch,
                        short_oid(&u.to.to_hex())
                    );
                }
            }
        }
    }
    match &report.outcome {
        SyncOutcome::FetchOnly => {}
        SyncOutcome::AlreadyUpToDate => out.push_str("\nAlready up-to-date with remote"),
        SyncOutcome::FastForwarded(bu) => {
            let _ = write!(
                out,
                "\nFast-forwarded {} {} -> {}",
                bu.branch,
                short_oid(&bu.from.to_hex()),
                short_oid(&bu.to.to_hex())
            );
        }
        SyncOutcome::Rebased {
            update,
            commits_replayed,
        } => {
            let _ = write!(
                out,
                "\nRebased {} commits onto {} ({} -> {})",
                commits_replayed,
                update.branch,
                short_oid(&update.from.to_hex()),
                short_oid(&update.to.to_hex())
            );
        }
        SyncOutcome::Merged {
            update,
            merge_commit,
        } => {
            let _ = write!(
                out,
                "\nMerged {} ({} -> {}); merge commit {}",
                update.branch,
                short_oid(&update.from.to_hex()),
                short_oid(&update.to.to_hex()),
                short_oid(&merge_commit.to_hex())
            );
        }
        SyncOutcome::Conflicted {
            branch,
            conflicted_paths,
        } => {
            let _ = write!(
                out,
                "\nConflicts left in {} ({} path{}); resolve and commit",
                branch,
                conflicted_paths.len(),
                if conflicted_paths.len() == 1 { "" } else { "s" }
            );
        }
    }
    out
}

fn short_oid(hex: &str) -> &str {
    &hex[..hex.len().min(7)]
}
