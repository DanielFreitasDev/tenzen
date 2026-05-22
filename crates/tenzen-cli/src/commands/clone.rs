//! `tz clone` — clone a remote repository.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_core::{Identity, LargePolicyConfig, Repository};
use tenzen_net::RemoteUrl;
use tenzen_oplog::{OpKind, Oplog};

use crate::error::report;

/// Object count above which `tz clone` automatically configures
/// large-file routing and notifies the user. Empirically calibrated
/// against typical "small" repos (rust-lang/log ~ 4k objects).
const AUTO_LARGE_OBJECT_THRESHOLD: usize = 50_000;
/// Byte threshold for the automatic large-file routing in cloned repos.
/// 1 MiB matches the spec's `min_size_bytes` recommendation.
const AUTO_LARGE_MIN_SIZE: u64 = 1024 * 1024;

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

    // Monorepo auto-detection: when the cloned repo has crossed the
    // object-count threshold, seed `large.toml` with a size threshold
    // so future `tz stage` calls route arbitrary big files into the
    // large-file store without an explicit `tz large track` invocation.
    let auto_large_applied =
        if report_data.objects_written >= AUTO_LARGE_OBJECT_THRESHOLD {
            apply_auto_large_policy(&repo).map_err(report)?
        } else {
            false
        };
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
            auto_large_policy_applied: bool,
            #[serde(flatten)]
            report: &'a tenzen_net::CloneReport,
        }
        crate::output::emit_data(
            "tz clone",
            &ClonePayload {
                url: &args.url,
                destination: dest.display().to_string(),
                auto_large_policy_applied: auto_large_applied,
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
        if auto_large_applied {
            println!(
                "Detected large repository ({} objects) — auto-configured \
                 large-file routing (.tenzen/large.toml: min_size_bytes = {})",
                report_data.objects_written, AUTO_LARGE_MIN_SIZE
            );
        }
    }
    Ok(())
}

/// Writes a `large.toml` with `min_size_bytes` set if the file doesn't
/// already exist (or only has empty defaults). Returns whether the
/// auto-policy actually got applied.
fn apply_auto_large_policy(repo: &Repository) -> Result<bool, tenzen_core::TenzenError> {
    let mut cfg = LargePolicyConfig::load(repo.root())?;
    if cfg.large.min_size_bytes.is_some() {
        // User (or a previous auto-detect) already set a threshold —
        // don't overwrite their intent.
        return Ok(false);
    }
    cfg.large.min_size_bytes = Some(AUTO_LARGE_MIN_SIZE);
    cfg.save(repo.root())?;
    Ok(true)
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
