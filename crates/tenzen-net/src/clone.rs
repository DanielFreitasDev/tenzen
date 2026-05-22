//! `tz clone` implementation — local-filesystem variant.

use std::path::Path;

use serde::Serialize;
use tenzen_core::TenzenError;

use crate::url::RemoteUrl;

/// Result of [`clone_local_at_ref`].
#[derive(Clone, Debug, Serialize)]
pub struct CloneAtRefReport {
    /// Underlying clone report (defaults branch, total branches, etc.).
    pub report: CloneReport,
    /// Commit OID the working tree was checked out to.
    pub resolved_commit: tenzen_core::ObjectId,
    /// The ref spec the caller passed (`"main"`, a hex OID, etc.).
    pub ref_spec: String,
}

/// Summary of a successful clone.
#[derive(Clone, Debug, Serialize)]
pub struct CloneReport {
    /// Name of the branch HEAD ended up on.
    pub default_branch: String,
    /// OID HEAD resolves to (Tenzen SHA-256).
    pub head_oid: tenzen_core::ObjectId,
    /// Number of branches that were fetched (i.e. how many entries
    /// `refs/remotes/origin/*` gained).
    pub branches_fetched: usize,
    /// Number of objects newly written to the Tenzen store.
    pub objects_written: usize,
}

/// Clones `url` into `dest`, translating Git objects into Tenzen objects.
///
/// Local filesystem remotes are the tested baseline. Non-local schemes
/// are passed through the `gix` transport cache and should be treated
/// as experimental until covered by broader integration tests.
pub fn clone_local(url: &RemoteUrl, dest: &Path) -> Result<CloneReport, TenzenError> {
    use crate::remote::{LocalRemoteSource, RemoteSource};
    use crate::translate::{HashMapStore, Translator};
    use tenzen_core::{RemoteEntry, RepoConfig, Repository};

    // Open the source first so we fail fast on a missing/invalid remote
    // before we touch `dest`.
    let source = LocalRemoteSource::open_url(url)?;
    let default_branch = source.default_branch()?;
    let heads = source.list_heads()?;
    if !heads.iter().any(|(name, _)| name == &default_branch) {
        return Err(TenzenError::NetworkError {
            reason: format!("default branch {default_branch:?} not found on remote"),
        });
    }

    // Initialise the destination repository. `Repository::init` errors
    // if `dest/.tenzen` already exists.
    let repo = Repository::init(dest)?;

    // Translate every reachable commit from every branch tip. The
    // cache makes shared trees/blobs only get encoded once.
    let mut hash_map = HashMapStore::load(repo.root())?;
    let mut translator = Translator::new(source.gix(), repo.store(), &mut hash_map);
    let mut tenzen_branches: Vec<(String, tenzen_core::ObjectId)> = Vec::new();
    for (name, sha1) in &heads {
        let tenzen_oid = translator.translate_commit_reachable(*sha1)?;
        tenzen_branches.push((name.clone(), tenzen_oid));
    }
    let objects_written = translator.written;
    drop(translator);
    hash_map.save()?;

    // Refs: write origin/<branch> for every branch, and heads/<default>
    // for the default branch. HEAD points at the default symref.
    let mut head_oid: Option<tenzen_core::ObjectId> = None;
    for (name, tenzen_oid) in &tenzen_branches {
        repo.refs()
            .write_remote_branch("origin", name, *tenzen_oid)?;
        if name == &default_branch {
            repo.refs().write_branch(name, *tenzen_oid)?;
            head_oid = Some(*tenzen_oid);
        }
    }
    repo.refs().write_head_symref(&default_branch)?;
    let head_oid = head_oid.ok_or_else(|| TenzenError::NetworkError {
        reason: format!(
            "default branch {default_branch:?} present in heads list but missing in translation"
        ),
    })?;

    // Persist the remote configuration.
    let mut cfg = RepoConfig::load(repo.root())?;
    cfg.remotes.insert(
        "origin".to_string(),
        RemoteEntry {
            url: url.original.clone(),
        },
    );
    cfg.save(repo.root())?;

    // Lay out the working tree from the default branch's tree.
    repo.checkout_initial_tree(head_oid)?;

    Ok(CloneReport {
        default_branch,
        head_oid,
        branches_fetched: tenzen_branches.len(),
        objects_written,
    })
}

/// Clones `url` into `dest` and then lands the working tree at `ref_spec`.
///
/// `ref_spec` is matched in this order:
/// 1. A 64-character lowercase hex string is treated as a Tenzen
///    [`ObjectId`](tenzen_core::ObjectId). The OID must exist in the
///    cloned object store.
/// 2. Otherwise, treated as a branch name. The clone fetches every
///    branch under `refs/heads/`, so any of them is reachable.
///
/// Anything else returns [`TenzenError::DependencyRefNotResolved`].
pub fn clone_local_at_ref(
    url: &RemoteUrl,
    dest: &Path,
    ref_spec: &str,
) -> Result<CloneAtRefReport, TenzenError> {
    use tenzen_core::{DiscoverResult, Repository};

    let report = clone_local(url, dest)?;
    let DiscoverResult::Tenzen(repo) = Repository::discover(dest)? else {
        // `clone_local` always creates a Tenzen repo at `dest`; this branch
        // is reachable only if something racey deleted `.tenzen/` in between.
        return Err(TenzenError::NetworkError {
            reason: format!("destination {} is not a Tenzen repository", dest.display()),
        });
    };

    // 1. Pinning by commit OID — accept any 64-char lowercase hex that
    //    decodes and points at an object we have.
    if let Some(oid) = parse_full_hex_oid(ref_spec) {
        if !repo.store().contains(oid) {
            return Err(TenzenError::DependencyRefNotResolved {
                spec: ref_spec.to_string(),
            });
        }
        // Detach HEAD at the requested commit and lay the tree out.
        repo.refs().write_head_detached(oid)?;
        repo.checkout_initial_tree(oid)?;
        return Ok(CloneAtRefReport {
            report,
            resolved_commit: oid,
            ref_spec: ref_spec.to_string(),
        });
    }

    // 2. Pinning by branch name. The default branch is already checked
    //    out so the early-return saves a no-op switch.
    if ref_spec == report.default_branch {
        return Ok(CloneAtRefReport {
            resolved_commit: report.head_oid,
            ref_spec: ref_spec.to_string(),
            report,
        });
    }
    let Some(target) = repo.refs().read_branch(ref_spec)? else {
        return Err(TenzenError::DependencyRefNotResolved {
            spec: ref_spec.to_string(),
        });
    };
    repo.switch_branch(ref_spec)?;
    Ok(CloneAtRefReport {
        report,
        resolved_commit: target,
        ref_spec: ref_spec.to_string(),
    })
}

fn parse_full_hex_oid(s: &str) -> Option<tenzen_core::ObjectId> {
    if s.len() == tenzen_core::ObjectId::HEX_SIZE
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        tenzen_core::ObjectId::from_hex(s).ok()
    } else {
        None
    }
}
