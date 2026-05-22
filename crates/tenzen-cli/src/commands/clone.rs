//! `tz clone` — clone a remote repository.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_core::{Identity, Repository};
use tenzen_net::RemoteUrl;
use tenzen_oplog::{OpKind, Oplog};

use crate::error::report;

/// Arguments accepted by `tz clone`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// URL of the remote repository.
    pub url: String,
    /// Destination directory (defaults to the repository name).
    pub directory: Option<PathBuf>,
}

/// Entry point for `tz clone`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let url = RemoteUrl::parse(&args.url).map_err(report)?;
    let cwd = std::env::current_dir().into_diagnostic()?;
    let dest = match args.directory {
        Some(d) => {
            if d.is_absolute() {
                d
            } else {
                cwd.join(d)
            }
        }
        None => cwd.join(url.default_directory_name()),
    };

    let report_data = tenzen_net::clone_local(&url, &dest).map_err(report)?;

    // Record the clone in the oplog. The repo is fresh, so the
    // "before" snapshot is whatever an empty `.tenzen/` looks like
    // (captured after init but before any objects/refs were written).
    let repo = Repository::open(&dest).map_err(report)?;
    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let after = repo.snapshot_state().map_err(report)?;
    // Reconstruct an empty pre-clone snapshot. The only piece HEAD
    // could be at after init is `Symref { branch: <default>, target: None }`.
    let before = empty_snapshot_for(&after);

    let identity = Identity::resolve(repo.root()).ok();
    let description = format!(
        "clone {} into {} ({} {})",
        args.url,
        dest.display(),
        report_data.branches_fetched,
        if report_data.branches_fetched == 1 {
            "branch"
        } else {
            "branches"
        }
    );
    oplog
        .record(
            OpKind::Clone {
                url: args.url.clone(),
                default_branch: report_data.default_branch.clone(),
                head_oid: report_data.head_oid,
                branches_fetched: report_data.branches_fetched,
            },
            description,
            identity.as_ref(),
            before,
            after,
        )
        .map_err(report)?;

    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct ClonePayload<'a> {
            url: &'a str,
            destination: String,
            #[serde(flatten)]
            report: &'a tenzen_net::CloneReport,
        }
        crate::output::emit_data(
            "tz clone",
            &ClonePayload {
                url: &args.url,
                destination: dest.display().to_string(),
                report: &report_data,
            },
        );
    } else {
        println!(
            "Cloned {} into {} (branch {}, {} object{} written)",
            args.url,
            dest.display(),
            report_data.default_branch,
            report_data.objects_written,
            if report_data.objects_written == 1 {
                ""
            } else {
                "s"
            },
        );
    }
    Ok(())
}

/// Synthesises the snapshot that the repo would have produced right
/// after `Repository::init` (HEAD points at the default branch with no
/// target, no branches, no remotes, empty index, no merge in progress).
fn empty_snapshot_for(after: &tenzen_core::RefSnapshot) -> tenzen_core::RefSnapshot {
    use std::collections::BTreeMap;
    use tenzen_core::HeadSnapshot;
    let head_branch = match &after.head {
        HeadSnapshot::Symref { branch, .. } => branch.clone(),
        HeadSnapshot::Detached { .. } => "main".to_string(),
    };
    tenzen_core::RefSnapshot {
        head: HeadSnapshot::Symref {
            branch: head_branch,
            target: None,
        },
        branches: BTreeMap::new(),
        index: tenzen_core::Index::empty(),
        merge_head: None,
        remote_branches: BTreeMap::new(),
        large_policy: None,
        dependencies: None,
        dependency_lock: None,
        config: None,
    }
}
