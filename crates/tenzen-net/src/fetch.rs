//! `tz sync` (fetch step) — pulls new commits from a configured remote
//! into the remote-tracking ref set.

use serde::Serialize;
use tenzen_core::{Repository, TenzenError};
use tenzen_oplog::RefUpdate;

use crate::remote::{LocalRemoteSource, RemoteSource};
use crate::translate::{HashMapStore, Translator};
use crate::url::RemoteUrl;

/// Summary of a successful fetch.
#[derive(Clone, Debug, Serialize)]
pub struct FetchReport {
    /// Remote name fetched from (e.g. `"origin"`).
    pub remote: String,
    /// One entry per branch — captures the before/after OIDs.
    pub ref_updates: Vec<RefUpdate>,
    /// Number of objects newly written by this fetch.
    pub objects_written: usize,
}

/// Fetches from `remote_name`, updating `refs/remotes/<remote>/*` and
/// translating new objects into the Tenzen store.
pub fn fetch(repo: &Repository, remote_name: &str) -> Result<FetchReport, TenzenError> {
    use tenzen_core::RepoConfig;

    let cfg = RepoConfig::load(repo.root())?;
    let entry = cfg
        .remotes
        .get(remote_name)
        .ok_or_else(|| TenzenError::RemoteNotFound {
            name: remote_name.to_string(),
        })?;
    let url = RemoteUrl::parse(&entry.url)?;
    let source = LocalRemoteSource::open_url(&url)?;

    let mut hash_map = HashMapStore::load(repo.root())?;
    let mut updates: Vec<RefUpdate> = Vec::new();
    let written;
    {
        let mut translator = Translator::new(source.gix(), repo.store(), &mut hash_map);
        for (name, sha1) in source.list_heads()? {
            let new_oid = translator.translate_commit_reachable(sha1)?;
            let prev_oid = repo.refs().read_remote_branch(remote_name, &name)?;
            if prev_oid != Some(new_oid) {
                repo.refs()
                    .write_remote_branch(remote_name, &name, new_oid)?;
                updates.push(RefUpdate {
                    branch: name,
                    from: prev_oid,
                    to: new_oid,
                });
            }
        }
        written = translator.written;
    }
    hash_map.save()?;

    Ok(FetchReport {
        remote: remote_name.to_string(),
        ref_updates: updates,
        objects_written: written,
    })
}
