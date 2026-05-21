//! `tz clone` implementation — local-filesystem variant.

use std::path::Path;

use tenzen_core::TenzenError;

use crate::url::RemoteUrl;

/// Summary of a successful clone.
#[derive(Clone, Debug)]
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
/// Phase 5 supports only [`RemoteUrl`]s whose scheme is `Local` (i.e.
/// `file:///` URLs and plain filesystem paths); other schemes return
/// [`TenzenError::NetworkUnsupportedScheme`].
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
