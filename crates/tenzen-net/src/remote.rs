//! `RemoteSource` — read-only view of another repository's refs and objects.
//!
//! Two ways to open a source:
//!   * [`LocalRemoteSource::open`] / [`LocalRemoteSource::open_local_url`]
//!     for `file://` URLs and plain filesystem paths — opens a `gix::Repository`
//!     directly on disk.
//!   * [`LocalRemoteSource::open_network`] for `https://`, `ssh://`, and
//!     `git://` URLs — uses `gix::clone::PrepareFetch` to mirror the
//!     remote into a bare cache directory derived from the URL, then
//!     opens that cache.
//!
//! In both cases the trait surface is the same; downstream `fetch` /
//! `clone` / `push` code never needs to distinguish.

use std::path::{Path, PathBuf};

use tenzen_core::{ObjectId, TenzenError};

use crate::url::{RemoteUrl, UrlScheme};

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

/// A `RemoteSource` backed by a Git repository on disk. For network
/// URLs the source is materialised into a temporary bare clone first
/// (see [`Self::open_network`]) and then opened the same way.
pub(crate) struct LocalRemoteSource {
    repo: gix::Repository,
    /// When this source represents a network clone, the cache lives at
    /// the path stored here. Kept around so callers can locate the bare
    /// repo (e.g. for incremental fetches) but ownership of cleanup
    /// belongs to the cache layer below.
    _cache_dir: Option<PathBuf>,
}

impl LocalRemoteSource {
    /// Opens the Git repository at `path`.
    pub fn open(path: &Path) -> Result<Self, TenzenError> {
        let repo = gix::open(path).map_err(|e| TenzenError::NetworkError {
            reason: format!("open Git repo at {}: {e}", path.display()),
        })?;
        Ok(Self {
            repo,
            _cache_dir: None,
        })
    }

    /// Opens whatever scheme a [`RemoteUrl`] resolves to. Routes
    /// network URLs through [`Self::open_network`] and local URLs
    /// through [`Self::open`].
    pub fn open_url(url: &RemoteUrl) -> Result<Self, TenzenError> {
        match url.scheme {
            UrlScheme::Local => {
                let path = url.require_local()?;
                Self::open(path)
            }
            UrlScheme::Http | UrlScheme::Ssh | UrlScheme::Git => Self::open_network(url),
        }
    }

    /// Materialises `url` into a bare cache directory under the system
    /// temp dir (named after a hash of the URL so repeated fetches reuse
    /// it). Uses `gix::clone::PrepareFetch` to drive the underlying
    /// HTTP/SSH/Git transport.
    pub fn open_network(url: &RemoteUrl) -> Result<Self, TenzenError> {
        let cache_dir = network_cache_dir(url);
        // If a previous run already mirrored this URL, refresh it; gix
        // will refuse to re-init a non-empty directory, so re-opening
        // the existing cache and then running an incremental fetch is
        // both faster and more correct.
        if cache_dir.join("HEAD").exists() || cache_dir.join(".git").exists() {
            let repo = gix::open(&cache_dir).map_err(|e| TenzenError::NetworkError {
                reason: format!("reopen cached remote at {}: {e}", cache_dir.display()),
            })?;
            // Best-effort incremental fetch: ignore errors here so an
            // offline reuse of the cache still works for read-only flows
            // like `tz dependency lock`.
            refresh_cache(&repo, url);
            return Ok(Self {
                repo,
                _cache_dir: Some(cache_dir),
            });
        }
        if let Some(parent) = cache_dir.parent() {
            std::fs::create_dir_all(parent).map_err(|source| TenzenError::IoAt {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        let gix_url = gix::url::parse(url.original.as_bytes().into()).map_err(|e| {
            TenzenError::NetworkError {
                reason: format!("parse remote URL {:?}: {e}", url.original),
            }
        })?;
        let mut prepare = gix::clone::PrepareFetch::new(
            gix_url,
            &cache_dir,
            gix::create::Kind::Bare,
            gix::create::Options::default(),
            gix::open::Options::isolated(),
        )
        .map_err(|e| TenzenError::NetworkError {
            reason: format!("prepare clone for {:?}: {e}", url.original),
        })?;

        let interrupt = std::sync::atomic::AtomicBool::new(false);
        let (repo, _outcome) = prepare
            .fetch_only(gix::progress::Discard, &interrupt)
            .map_err(|e| TenzenError::NetworkError {
                reason: format!("fetch from {:?}: {e}", url.original),
            })?;
        Ok(Self {
            repo,
            _cache_dir: Some(cache_dir),
        })
    }
}

/// Best-effort incremental refresh of a network cache. Used when we
/// reopen a previously-mirrored remote — failures here are non-fatal so
/// offline flows (e.g. `tz dependency lock`) keep working.
fn refresh_cache(repo: &gix::Repository, url: &RemoteUrl) {
    let Ok(gix_url) = gix::url::parse(url.original.as_bytes().into()) else {
        return;
    };
    let Ok(remote) = repo.remote_at(gix_url) else {
        return;
    };
    let Ok(remote) = remote.with_refspecs(
        Some("+refs/heads/*:refs/heads/*"),
        gix::remote::Direction::Fetch,
    ) else {
        return;
    };
    let interrupt = std::sync::atomic::AtomicBool::new(false);
    let Ok(connection) = remote.connect(gix::remote::Direction::Fetch) else {
        return;
    };
    let Ok(prepare) = connection.prepare_fetch(
        gix::progress::Discard,
        gix::remote::ref_map::Options::default(),
    ) else {
        return;
    };
    let _ = prepare.receive(gix::progress::Discard, &interrupt);
}

/// Stable, URL-derived path under the system temp dir. Reused across
/// runs so subsequent fetches benefit from gix's pack cache.
fn network_cache_dir(url: &RemoteUrl) -> PathBuf {
    let hash = ObjectId::hash_bytes(url.original.as_bytes()).to_hex();
    std::env::temp_dir()
        .join("tenzen-net-cache")
        .join(&hash[..16])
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
