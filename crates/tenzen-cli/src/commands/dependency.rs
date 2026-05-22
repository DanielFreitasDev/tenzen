//! `tz dependency` — versioned dependencies (replacement for submodules).

use std::path::{Path, PathBuf};

use clap::Subcommand;
use miette::{miette, IntoDiagnostic, Result};
use tenzen_core::{
    DependencyEntry, DependencyLock, DependencyManifest, Identity, LockedDependency, ObjectId,
    Repository, TenzenError,
};
use tenzen_net::{clone_local_at_ref, RemoteUrl};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Subcommands accepted under `tz dependency`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Add a new versioned dependency.
    Add {
        /// Local subpath where the dependency should live.
        path: PathBuf,
        /// URL of the dependency's repository.
        url: String,
        /// Reference (branch name or 64-char commit OID) to pin.
        /// Defaults to the upstream's default branch.
        #[arg(long)]
        r#ref: Option<String>,
    },
    /// Update branch-pinned dependencies to their upstream tips.
    Update,
    /// Regenerate the deterministic `tenzen.lock` from the manifest.
    Lock,
}

/// Entry point for `tz dependency`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(action: Action) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    match action {
        Action::Add { path, url, r#ref } => add(&repo, &path, &url, r#ref.as_deref()),
        Action::Update => update(&repo),
        Action::Lock => lock(&repo),
    }
}

fn add(repo: &Repository, subpath: &Path, url: &str, ref_arg: Option<&str>) -> Result<()> {
    let path_str = subpath
        .to_str()
        .ok_or_else(|| miette!("dependency path must be valid UTF-8"))?
        .to_string();

    let parsed_url = RemoteUrl::parse(url).map_err(report)?;
    let dest = repo.root().join(subpath);
    if dest.exists() {
        return Err(miette!(
            "dependency destination {} already exists",
            dest.display()
        ));
    }

    let mut oplog = Oplog::open(repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;

    let mut manifest = DependencyManifest::load(repo.root()).map_err(report)?;
    if manifest.deps.contains_key(&path_str) {
        return Err(report(TenzenError::DependencyAlreadyTracked {
            path: path_str,
        }));
    }

    // Resolve effective ref: explicit --ref or upstream's default branch.
    let ref_spec = match ref_arg {
        Some(s) => s.to_string(),
        None => default_branch_of(&parsed_url)?,
    };

    let report_ = clone_local_at_ref(&parsed_url, &dest, &ref_spec).map_err(report)?;
    let resolved_commit = report_.resolved_commit;

    manifest.deps.insert(
        path_str.clone(),
        DependencyEntry {
            url: url.to_string(),
            r#ref: ref_spec.clone(),
        },
    );
    manifest.save(repo.root()).map_err(report)?;

    let mut lockfile = DependencyLock::load(repo.root()).map_err(report)?;
    lockfile.deps.insert(
        path_str.clone(),
        LockedDependency {
            url: url.to_string(),
            r#ref: ref_spec.clone(),
            resolved_commit,
        },
    );
    lockfile.save(repo.root()).map_err(report)?;

    let after = repo.snapshot_state().map_err(report)?;
    let identity = Identity::resolve_optional(repo.root()).map_err(report)?;

    let description = format!("added dependency {path_str} ({ref_spec} → {resolved_commit:.7})");
    oplog
        .record(
            OpKind::DependencyAdd {
                path: path_str.clone(),
                url: url.to_string(),
                r#ref: ref_spec,
                commit_oid: resolved_commit,
            },
            description,
            identity.as_ref(),
            before,
            after,
        )
        .map_err(report)?;

    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct AddPayload {
            path: String,
            url: String,
            r#ref: String,
            resolved_commit: String,
        }
        crate::output::emit_data(
            "tz dependency",
            &AddPayload {
                path: path_str,
                url: url.to_string(),
                r#ref: report_.ref_spec,
                resolved_commit: resolved_commit.to_hex(),
            },
        );
    } else {
        println!("Added dependency {path_str} from {url}\n  resolved commit: {resolved_commit}");
    }
    Ok(())
}

fn update(repo: &Repository) -> Result<()> {
    let mut oplog = Oplog::open(repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;

    let manifest = DependencyManifest::load(repo.root()).map_err(report)?;
    let mut lockfile = DependencyLock::load(repo.root()).map_err(report)?;
    let mut count = 0usize;

    for (path, entry) in &manifest.deps {
        let Some(new_commit) = resolve_ref_against_upstream(&entry.url, &entry.r#ref)? else {
            continue;
        };
        let prev = lockfile.deps.get(path).map(|l| l.resolved_commit);
        if prev != Some(new_commit) {
            count += 1;
        }
        lockfile.deps.insert(
            path.clone(),
            LockedDependency {
                url: entry.url.clone(),
                r#ref: entry.r#ref.clone(),
                resolved_commit: new_commit,
            },
        );
    }

    lockfile.save(repo.root()).map_err(report)?;

    let after = repo.snapshot_state().map_err(report)?;
    let identity = Identity::resolve_optional(repo.root()).map_err(report)?;
    let description = if count == 0 {
        "dependency update: lockfile already up to date".to_string()
    } else {
        format!("dependency update: {count} entry(ies) advanced")
    };
    oplog
        .record(
            OpKind::DependencyUpdate { count },
            description,
            identity.as_ref(),
            before,
            after,
        )
        .map_err(report)?;

    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct UpdatePayload {
            advanced: usize,
        }
        crate::output::emit_data("tz dependency", &UpdatePayload { advanced: count });
        return Ok(());
    }
    if count == 0 {
        println!("Lockfile already up to date.");
    } else {
        println!(
            "Advanced {count} dependency(ies). Note: working trees were not re-checked-out; \
             remove and re-add a dependency, or wait for `tz dependency sync` (future), to land \
             the new commit on disk."
        );
    }
    Ok(())
}

fn lock(repo: &Repository) -> Result<()> {
    let mut oplog = Oplog::open(repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;

    let manifest = DependencyManifest::load(repo.root()).map_err(report)?;
    let mut lockfile = DependencyLock::default();
    for (path, entry) in &manifest.deps {
        let Some(new_commit) = resolve_ref_against_upstream(&entry.url, &entry.r#ref)? else {
            return Err(report(TenzenError::DependencyRefNotResolved {
                spec: entry.r#ref.clone(),
            }));
        };
        lockfile.deps.insert(
            path.clone(),
            LockedDependency {
                url: entry.url.clone(),
                r#ref: entry.r#ref.clone(),
                resolved_commit: new_commit,
            },
        );
    }
    lockfile.save(repo.root()).map_err(report)?;

    let after = repo.snapshot_state().map_err(report)?;
    let identity = Identity::resolve_optional(repo.root()).map_err(report)?;
    oplog
        .record(
            OpKind::DependencyLock,
            "regenerated tenzen.lock".to_string(),
            identity.as_ref(),
            before,
            after,
        )
        .map_err(report)?;

    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct LockPayload {
            entries: usize,
        }
        crate::output::emit_data(
            "tz dependency",
            &LockPayload {
                entries: lockfile.deps.len(),
            },
        );
        return Ok(());
    }
    println!(
        "Regenerated tenzen.lock with {} entries.",
        lockfile.deps.len()
    );
    Ok(())
}

/// Resolves `ref_spec` against the upstream at `url` and returns the
/// Tenzen commit OID. For branch refs this performs a throwaway clone
/// into a tempdir — wasteful but correct, and acceptable for Phase 7.
///
/// Returns `Ok(None)` only when the ref-spec couldn't be resolved at
/// all (the caller decides whether to keep going or error).
fn resolve_ref_against_upstream(url: &str, ref_spec: &str) -> Result<Option<ObjectId>> {
    let parsed = RemoteUrl::parse(url).map_err(report)?;
    let tmp = tempfile::TempDir::new().into_diagnostic()?;
    // `clone_local_at_ref` requires an empty destination; tempfile gives
    // us one. Its internal `Repository::init` lays down `.tenzen/`.
    let scratch = tmp.path().join("repo");
    let report_ = clone_local_at_ref(&parsed, &scratch, ref_spec);
    match report_ {
        Ok(r) => Ok(Some(r.resolved_commit)),
        Err(TenzenError::DependencyRefNotResolved { .. }) => Ok(None),
        Err(other) => Err(report(other)),
    }
}

fn default_branch_of(url: &RemoteUrl) -> Result<String> {
    // The cheapest way to discover the default branch right now is to
    // bounce through a temp-clone; that's wasteful but localised. A
    // future refactor can expose this from tenzen-net directly.
    let tmp = tempfile::TempDir::new().into_diagnostic()?;
    let scratch = tmp.path().join("probe");
    // `clone_local` lays the default branch down; we then read the
    // symref name from the resulting Tenzen repo.
    tenzen_net::clone_local(url, &scratch).map_err(report)?;
    let repo = Repository::open(&scratch).map_err(report)?;
    match repo.refs().read_head().map_err(report)? {
        tenzen_core::HeadState::Symref { branch, .. } => Ok(branch),
        tenzen_core::HeadState::Detached(_) => {
            Err(miette!("upstream has no default branch (HEAD is detached)"))
        }
    }
}
