//! `RemoteSource` — read-only view of another repository's refs and objects.
//!
//! Phase 5 only ships one implementor, [`LocalRemoteSource`], which
//! wraps `gix::Repository`. The trait exists so future phases can plug
//! HTTPS/SSH transports in without touching the clone/fetch orchestration.

use std::path::Path;

use tenzen_core::TenzenError;

use crate::url::RemoteUrl;

/// A read-only handle to a remote Git repository.
pub(crate) trait RemoteSource {
    /// Returns the short branch name the remote's HEAD symref points at.
    /// Falls back to `"main"` then `"master"` then the first
    /// alphabetical branch when the symref is missing.
    fn default_branch(&self) -> Result<String, TenzenError>;

    /// Returns every branch under `refs/heads/`. Pairs are `(short_name, oid)`.
    fn list_heads(&self) -> Result<Vec<(String, gix::ObjectId)>, TenzenError>;

    /// Borrows the underlying `gix::Repository`, used by the translator to
    /// look up objects on demand.
    fn gix(&self) -> &gix::Repository;
}

/// A `RemoteSource` backed by a local Git repository (or bare directory).
pub(crate) struct LocalRemoteSource {
    repo: gix::Repository,
}

impl LocalRemoteSource {
    /// Opens the Git repository at `path`.
    pub fn open(path: &Path) -> Result<Self, TenzenError> {
        let repo = gix::open(path).map_err(|e| TenzenError::NetworkError {
            reason: format!("open Git repo at {}: {e}", path.display()),
        })?;
        Ok(Self { repo })
    }

    /// Opens whatever scheme a [`RemoteUrl`] resolves to. Errors with
    /// [`TenzenError::NetworkUnsupportedScheme`] for non-local schemes.
    pub fn open_url(url: &RemoteUrl) -> Result<Self, TenzenError> {
        let path = url.require_local()?;
        Self::open(path)
    }
}

impl RemoteSource for LocalRemoteSource {
    fn default_branch(&self) -> Result<String, TenzenError> {
        // Try the symbolic HEAD first.
        if let Ok(head) = self.repo.head() {
            if let Some(ref_name) = head.referent_name() {
                let full = ref_name.as_bstr().to_string();
                if let Some(short) = full.strip_prefix("refs/heads/") {
                    return Ok(short.to_string());
                }
            }
        }
        // Fall back to scanning refs/heads/.
        let names: Vec<String> = self
            .repo
            .references()
            .map_err(|e| TenzenError::NetworkError {
                reason: format!("list refs: {e}"),
            })?
            .local_branches()
            .map_err(|e| TenzenError::NetworkError {
                reason: format!("list local branches: {e}"),
            })?
            .filter_map(Result::ok)
            .filter_map(|r| {
                r.name()
                    .as_bstr()
                    .to_string()
                    .strip_prefix("refs/heads/")
                    .map(str::to_string)
            })
            .collect();
        if names.iter().any(|n| n == "main") {
            return Ok("main".to_string());
        }
        if names.iter().any(|n| n == "master") {
            return Ok("master".to_string());
        }
        let mut sorted = names;
        sorted.sort();
        sorted.into_iter().next().ok_or(TenzenError::NetworkError {
            reason: "remote has no branches".to_string(),
        })
    }

    fn list_heads(&self) -> Result<Vec<(String, gix::ObjectId)>, TenzenError> {
        let mut out = Vec::new();
        let refs = self
            .repo
            .references()
            .map_err(|e| TenzenError::NetworkError {
                reason: format!("list refs: {e}"),
            })?;
        let branches = refs
            .local_branches()
            .map_err(|e| TenzenError::NetworkError {
                reason: format!("list local branches: {e}"),
            })?;
        for r in branches {
            let mut reference = r.map_err(|e| TenzenError::NetworkError {
                reason: format!("iterate refs: {e}"),
            })?;
            let full = reference.name().as_bstr().to_string();
            let short = match full.strip_prefix("refs/heads/") {
                Some(s) => s.to_string(),
                None => continue,
            };
            let oid = reference
                .peel_to_id_in_place()
                .map_err(|e| TenzenError::NetworkError {
                    reason: format!("peel {full}: {e}"),
                })?
                .detach();
            out.push((short, oid));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    fn gix(&self) -> &gix::Repository {
        &self.repo
    }
}
