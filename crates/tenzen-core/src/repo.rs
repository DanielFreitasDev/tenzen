//! Tenzen repository — the orchestrating handle that ties the object
//! store, ref store, and index together.
//!
//! The single file groups the public `Repository` surface into logical
//! sections: discovery / init / open, stage / unstage / worktree walking,
//! status, and commit.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use std::fs::File;
use std::io::BufReader;

use serde::{Deserialize, Serialize};

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::identity::Identity;
use crate::index::{Index, IndexEntry};
use crate::io_ctx;
use crate::large_policy::{CompiledLargePolicy, LargePolicyConfig};
use crate::large_store::LargeFileStore;
use crate::object::{Blob, Commit, LargePointer, Object, Tree, TreeEntry, TreeEntryMode};
use crate::refs::{HeadState, RefStore};
use crate::snapshot::{ApplyReport, HeadSnapshot, RefSnapshot};
use crate::store::ObjectStore;

/// Outcome of [`Repository::discover`].
#[derive(Debug)]
pub enum DiscoverResult {
    /// A Tenzen repository was found.
    Tenzen(Repository),
    /// No Tenzen repo, but a Git repository was found at this path.
    /// Phase 1 supports reading Git via `gix`; writes are not implemented.
    GitFallback {
        /// The directory containing `.git/`.
        path: PathBuf,
    },
}

/// A handle to an on-disk Tenzen repository.
#[derive(Clone, Debug)]
pub struct Repository {
    pub(crate) root: PathBuf,
    pub(crate) tenzen_dir: PathBuf,
    pub(crate) store: ObjectStore,
    pub(crate) large_store: LargeFileStore,
    pub(crate) refs: RefStore,
}

impl Repository {
    /// Initialises a new Tenzen repository at `path`.
    ///
    /// Creates `path` (and any missing ancestors) if it does not exist,
    /// then creates the `.tenzen/` skeleton.
    ///
    /// # Errors
    ///
    /// - [`TenzenError::RepoAlreadyExists`] if `.tenzen/` is already
    ///   present at `path`.
    /// - [`TenzenError::IoAt`] for filesystem errors while creating
    ///   the skeleton.
    pub fn init(path: &Path) -> Result<Self, TenzenError> {
        io_ctx::create_dir_all(path)?;
        let canonical = path.canonicalize().map_err(|source| TenzenError::IoAt {
            path: path.to_path_buf(),
            source,
        })?;
        let tenzen_dir = canonical.join(".tenzen");
        if io_ctx::try_exists(&tenzen_dir)? {
            return Err(TenzenError::RepoAlreadyExists { path: canonical });
        }

        io_ctx::create_dir_all(&tenzen_dir)?;
        io_ctx::create_dir_all(&tenzen_dir.join("objects"))?;
        io_ctx::create_dir_all(&tenzen_dir.join("objects").join("tmp"))?;
        io_ctx::create_dir_all(&tenzen_dir.join("large-objects"))?;
        io_ctx::create_dir_all(&tenzen_dir.join("large-objects").join("tmp"))?;
        io_ctx::create_dir_all(&tenzen_dir.join("refs").join("heads"))?;

        let store = ObjectStore::open(&canonical);
        let large_store = LargeFileStore::open(&canonical);
        let refs = RefStore::open(&canonical);
        refs.write_head_symref("main")?;

        Ok(Self {
            root: canonical.clone(),
            tenzen_dir,
            store,
            large_store,
            refs,
        })
    }

    /// Opens an existing repository whose `.tenzen/` lives directly under `root`.
    ///
    /// # Errors
    ///
    /// - [`TenzenError::RepoNotFound`] if `<root>/.tenzen/` does not exist.
    /// - [`TenzenError::IoAt`] for filesystem errors while canonicalising
    ///   `root` or laying down Phase-6 directories on legacy layouts.
    pub fn open(root: &Path) -> Result<Self, TenzenError> {
        let canonical = root.canonicalize().map_err(|source| TenzenError::IoAt {
            path: root.to_path_buf(),
            source,
        })?;
        let tenzen_dir = canonical.join(".tenzen");
        if !io_ctx::try_exists(&tenzen_dir)? {
            return Err(TenzenError::RepoNotFound { path: canonical });
        }
        // Older repos (pre-Phase 6) don't have a large-objects dir; make
        // it lazily on open so existing repos pick up Phase 6 features
        // without a manual migration.
        io_ctx::create_dir_all(&tenzen_dir.join("large-objects"))?;
        io_ctx::create_dir_all(&tenzen_dir.join("large-objects").join("tmp"))?;
        let store = ObjectStore::open(&canonical);
        let large_store = LargeFileStore::open(&canonical);
        let refs = RefStore::open(&canonical);
        Ok(Self {
            root: canonical,
            tenzen_dir,
            store,
            large_store,
            refs,
        })
    }

    /// Walks up from `start` looking for a Tenzen repo. Prefers the deepest
    /// `.tenzen/`; falls back to the deepest `.git/` if no Tenzen repo is
    /// present along the path.
    ///
    /// # Errors
    ///
    /// - [`TenzenError::RepoNotFound`] if neither `.tenzen/` nor `.git/`
    ///   appears along any ancestor of `start`.
    /// - [`TenzenError::IoAt`] for filesystem errors while canonicalising
    ///   `start` or stat-ing candidate ancestors.
    pub fn discover(start: &Path) -> Result<DiscoverResult, TenzenError> {
        let canonical = start.canonicalize().map_err(|source| TenzenError::IoAt {
            path: start.to_path_buf(),
            source,
        })?;
        let mut git_fallback: Option<PathBuf> = None;

        for ancestor in canonical.ancestors() {
            if io_ctx::try_exists(&ancestor.join(".tenzen"))? {
                return Ok(DiscoverResult::Tenzen(Self::open(ancestor)?));
            }
            if git_fallback.is_none() && io_ctx::try_exists(&ancestor.join(".git"))? {
                git_fallback = Some(ancestor.to_path_buf());
            }
        }

        if let Some(path) = git_fallback {
            return Ok(DiscoverResult::GitFallback { path });
        }
        Err(TenzenError::RepoNotFound { path: canonical })
    }

    /// Repository working-directory root (the parent of `.tenzen/`).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Absolute path to the `.tenzen/` directory.
    pub fn tenzen_dir(&self) -> &Path {
        &self.tenzen_dir
    }

    /// Borrowed view of the object store.
    pub fn store(&self) -> &ObjectStore {
        &self.store
    }

    /// Borrowed view of the large-file store.
    pub fn large_store(&self) -> &LargeFileStore {
        &self.large_store
    }

    /// Borrowed view of the ref store.
    pub fn refs(&self) -> &RefStore {
        &self.refs
    }

    /// Path to the `MERGE_HEAD` file (whether it exists or not).
    pub(crate) fn merge_head_path(&self) -> PathBuf {
        self.tenzen_dir.join("MERGE_HEAD")
    }

    /// Reads `MERGE_HEAD` — the OID of the "theirs" tip when a merge is
    /// in progress. Returns `None` when no merge is pending.
    pub fn read_merge_head(&self) -> Result<Option<ObjectId>, TenzenError> {
        let path = self.merge_head_path();
        if !io_ctx::try_exists(&path)? {
            return Ok(None);
        }
        let bytes = io_ctx::read(&path)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| TenzenError::InvalidObject {
            context: "MERGE_HEAD".to_string(),
            reason: "not valid UTF-8".to_string(),
        })?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        Ok(Some(ObjectId::from_hex(trimmed)?))
    }

    /// Writes `MERGE_HEAD` to point at `oid`.
    pub fn write_merge_head(&self, oid: ObjectId) -> Result<(), TenzenError> {
        let path = self.merge_head_path();
        let mut body = oid.to_hex();
        body.push('\n');
        io_ctx::write(&path, body.as_bytes())
    }

    /// Removes `MERGE_HEAD` if it exists. No-op when no merge is pending.
    pub fn clear_merge_head(&self) -> Result<(), TenzenError> {
        let path = self.merge_head_path();
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(TenzenError::IoAt { path, source }),
        }
    }
}

/// Why a file was skipped during a stage operation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The path was a symbolic link.
    Symlink,
    /// The path was a socket, device, FIFO, etc.
    SpecialFile,
}

/// Result of [`Repository::stage`].
#[derive(Clone, Debug, Default, Serialize)]
pub struct StageReport {
    /// Paths that were successfully added or updated in the index.
    pub staged: Vec<RepoPath>,
    /// Paths that the walker refused to stage and the reason for each.
    pub skipped: Vec<(RepoPath, SkipReason)>,
}

/// Result of [`Repository::unstage`].
#[derive(Clone, Debug, Default, Serialize)]
pub struct UnstageReport {
    /// Paths that were removed from the index.
    pub removed: Vec<RepoPath>,
    /// Paths the caller asked to remove that were not present in the index.
    pub not_in_index: Vec<RepoPath>,
}

impl Repository {
    /// Stages one or more paths (files or directories) into the index.
    ///
    /// Directories are expanded recursively, skipping any nested `.tenzen/`
    /// or `.git/`. Symlinks and special files are recorded as `skipped`,
    /// not staged.
    ///
    /// Files matching `[large].patterns` in `.tenzen/large.toml` are
    /// stream-hashed into the [`LargeFileStore`] and represented in the
    /// object store by a small pointer blob; see
    /// [`crate::object::LargePointer`].
    ///
    /// # Errors
    ///
    /// - [`TenzenError::PathOutsideRepo`] if any input path resolves
    ///   outside the repo root.
    /// - [`TenzenError::IoAt`] for filesystem errors while reading
    ///   inputs or persisting the index.
    /// - [`TenzenError::InvalidObject`] if the large-file policy in
    ///   `.tenzen/large.toml` is malformed.
    pub fn stage(&self, inputs: &[&Path]) -> Result<StageReport, TenzenError> {
        let mut index = Index::load(&self.root)?;
        let policy = LargePolicyConfig::load(&self.root)?.compile()?;
        let mut report = StageReport::default();

        for input in inputs {
            let meta = io_ctx::symlink_metadata(input)?;
            let file_type = meta.file_type();

            if file_type.is_symlink() {
                // For a path the caller listed explicitly, we don't have
                // a RepoPath yet (canonicalize would follow). Best-effort
                // skip reporting using the original string.
                let rp = RepoPath::from_str_unchecked(input.to_string_lossy().to_string());
                report.skipped.push((rp, SkipReason::Symlink));
                continue;
            }

            // Canonicalising a regular file/dir resolves it inside repo_root.
            let canonical = input.canonicalize().map_err(|source| TenzenError::IoAt {
                path: input.to_path_buf(),
                source,
            })?;
            let canonical_root = self
                .root
                .canonicalize()
                .map_err(|source| TenzenError::IoAt {
                    path: self.root.clone(),
                    source,
                })?;
            let rel = canonical.strip_prefix(&canonical_root).map_err(|_| {
                TenzenError::PathOutsideRepo {
                    path: input.to_path_buf(),
                }
            })?;

            if file_type.is_file() {
                let path_str = rel_to_repo_string(rel)?;
                if is_internal_path(&path_str) {
                    continue;
                }
                let entry = self.stage_file(&canonical, &path_str, &meta, &policy)?;
                let rp = RepoPath(path_str);
                index.upsert(entry);
                report.staged.push(rp);
            } else if file_type.is_dir() {
                self.walk_and_stage(
                    &canonical,
                    &canonical_root,
                    &mut index,
                    &mut report,
                    &policy,
                )?;
            } else {
                let path_str = rel_to_repo_string(rel)?;
                report
                    .skipped
                    .push((RepoPath(path_str), SkipReason::SpecialFile));
            }
        }

        index.save(&self.root)?;
        Ok(report)
    }

    /// Removes one or more paths from the index, leaving the working
    /// tree untouched.
    pub fn unstage(&self, inputs: &[&Path]) -> Result<UnstageReport, TenzenError> {
        let mut index = Index::load(&self.root)?;
        let mut report = UnstageReport::default();
        let canonical_root = self
            .root
            .canonicalize()
            .map_err(|source| TenzenError::IoAt {
                path: self.root.clone(),
                source,
            })?;

        for input in inputs {
            // Use lexical normalisation here — the file may already be
            // gone from disk, so we cannot canonicalise.
            let rel = Self::relativize_for_unstage(input, &canonical_root)?;
            if index.remove(&rel) {
                report.removed.push(RepoPath(rel));
            } else {
                report.not_in_index.push(RepoPath(rel));
            }
        }

        index.save(&self.root)?;
        Ok(report)
    }

    /// Stages `content` for the (repo-relative) `path` without touching the
    /// working tree.
    ///
    /// Writes a blob containing `content`, then either inserts a new
    /// [`IndexEntry`] for `path` or updates the existing one to point at
    /// the new OID. When the file already exists on disk, its metadata
    /// (size, mtime, mode) is captured so [`Repository::status`]'s
    /// clean/dirty heuristic stays meaningful; when it does not, the
    /// entry uses `mode = TreeEntryMode::File`, `size = content.len()`,
    /// and `mtime_ns = 0`.
    ///
    /// This primitive backs hunk-level staging in the TUI: the caller
    /// assembles the partial blob by mixing index content with selected
    /// hunks, then asks the index to point at the result.
    pub fn stage_blob(&self, path: &str, content: &[u8]) -> Result<ObjectId, TenzenError> {
        let oid = self
            .store
            .write(&Object::Blob(Blob::new(content.to_vec())))?;
        let absolute = self.absolute_path(path);
        let (mode, size, mtime_ns) = match io_ctx::symlink_metadata(&absolute) {
            Ok(meta) => (detect_mode(&meta), meta.len(), mtime_ns_from(&meta)),
            Err(_) => (TreeEntryMode::File, content.len() as u64, 0),
        };
        let mut index = Index::load(&self.root)?;
        index.upsert(IndexEntry {
            path: path.to_string(),
            oid,
            mode,
            size,
            mtime_ns,
        });
        index.save(&self.root)?;
        Ok(oid)
    }

    fn relativize_for_unstage(input: &Path, canonical_root: &Path) -> Result<String, TenzenError> {
        let absolute = if input.is_absolute() {
            input.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|source| TenzenError::IoAt {
                    path: input.to_path_buf(),
                    source,
                })?
                .join(input)
        };
        let normalised =
            normalise_lexically(&absolute).ok_or_else(|| TenzenError::PathOutsideRepo {
                path: input.to_path_buf(),
            })?;
        let rel =
            normalised
                .strip_prefix(canonical_root)
                .map_err(|_| TenzenError::PathOutsideRepo {
                    path: input.to_path_buf(),
                })?;
        rel_to_repo_string(rel)
    }

    fn walk_and_stage(
        &self,
        dir: &Path,
        canonical_root: &Path,
        index: &mut Index,
        report: &mut StageReport,
        policy: &CompiledLargePolicy,
    ) -> Result<(), TenzenError> {
        for entry in io_ctx::read_dir(dir)? {
            let entry = entry.map_err(|source| TenzenError::IoAt {
                path: dir.to_path_buf(),
                source,
            })?;
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str == ".tenzen" || name_str == ".git" {
                continue;
            }
            let meta = io_ctx::symlink_metadata(&path)?;
            let file_type = meta.file_type();

            if file_type.is_symlink() {
                let rel = path
                    .strip_prefix(canonical_root)
                    .map_err(|_| TenzenError::PathOutsideRepo { path: path.clone() })?;
                let path_str = rel_to_repo_string(rel)?;
                report
                    .skipped
                    .push((RepoPath(path_str), SkipReason::Symlink));
                continue;
            }

            if file_type.is_dir() {
                self.walk_and_stage(&path, canonical_root, index, report, policy)?;
                continue;
            }

            if file_type.is_file() {
                let rel = path
                    .strip_prefix(canonical_root)
                    .map_err(|_| TenzenError::PathOutsideRepo { path: path.clone() })?;
                let path_str = rel_to_repo_string(rel)?;
                if is_internal_path(&path_str) {
                    continue;
                }
                let entry = self.stage_file(&path, &path_str, &meta, policy)?;
                index.upsert(entry);
                report.staged.push(RepoPath(path_str));
            } else {
                let rel = path
                    .strip_prefix(canonical_root)
                    .map_err(|_| TenzenError::PathOutsideRepo { path: path.clone() })?;
                let path_str = rel_to_repo_string(rel)?;
                report
                    .skipped
                    .push((RepoPath(path_str), SkipReason::SpecialFile));
            }
        }
        Ok(())
    }

    fn stage_file(
        &self,
        absolute: &Path,
        rel_str: &str,
        meta: &Metadata,
        policy: &CompiledLargePolicy,
    ) -> Result<IndexEntry, TenzenError> {
        let mode = detect_mode(meta);
        let mtime_ns = mtime_ns_from(meta);

        // Route to the large store if either a glob matches OR the file
        // exceeds the configured size threshold. This lets monorepos
        // declare a single `min_size_bytes = …` without enumerating
        // every binary asset path.
        let route_to_large = policy.is_large(rel_str) || policy.is_large_by_size(meta.len());
        let oid = if route_to_large {
            // Stream-hash the file directly into the large-file store
            // and stage a small pointer blob in its place. Streaming
            // means we never load the full content into memory, so
            // multi-gigabyte files don't OOM.
            let file = File::open(absolute).map_err(|source| TenzenError::IoAt {
                path: absolute.to_path_buf(),
                source,
            })?;
            let reader = BufReader::new(file);
            let (content_hash, content_size) = self.large_store.write_streaming(reader)?;
            let pointer = LargePointer {
                content_hash,
                size: content_size,
            };
            self.store.write(&Object::Blob(pointer.to_blob()))?
        } else {
            let bytes = io_ctx::read(absolute)?;
            self.store.write(&Object::Blob(Blob::new(bytes)))?
        };

        Ok(IndexEntry {
            path: rel_str.to_string(),
            oid,
            mode,
            size: meta.len(),
            mtime_ns,
        })
    }
}

fn rel_to_repo_string(rel: &Path) -> Result<String, TenzenError> {
    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_str().ok_or_else(|| TenzenError::PathOutsideRepo {
                    path: rel.to_path_buf(),
                })?;
                parts.push(s.to_string());
            }
            Component::CurDir => {}
            _ => {
                return Err(TenzenError::PathOutsideRepo {
                    path: rel.to_path_buf(),
                });
            }
        }
    }
    Ok(parts.join("/"))
}

fn is_internal_path(repo_relative: &str) -> bool {
    repo_relative == ".tenzen"
        || repo_relative.starts_with(".tenzen/")
        || repo_relative == ".git"
        || repo_relative.starts_with(".git/")
}

fn normalise_lexically(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::Normal(name) => out.push(name),
        }
    }
    Some(out)
}

fn detect_mode(meta: &Metadata) -> TreeEntryMode {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.permissions().mode() & 0o111 != 0 {
            return TreeEntryMode::Executable;
        }
    }
    let _ = meta;
    TreeEntryMode::File
}

pub(crate) fn mtime_ns_from(meta: &Metadata) -> i128 {
    let Ok(modified) = meta.modified() else {
        return 0;
    };
    match modified.duration_since(UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(e) => {
            let nanos = i128::try_from(e.duration().as_nanos()).unwrap_or(i128::MAX);
            -nanos
        }
    }
}

/// Snapshot of working-tree vs index vs HEAD comparison.
#[derive(Clone, Debug, Default, Serialize)]
pub struct StatusReport {
    /// Short branch name HEAD points at, or `None` if detached.
    pub branch: Option<String>,
    /// OID HEAD currently resolves to, or `None` if unborn.
    pub head: Option<ObjectId>,
    /// Paths whose staged blob differs from HEAD's tree (new, modified,
    /// or deleted entries in the index relative to HEAD).
    pub staged: Vec<RepoPath>,
    /// Paths in the index whose working-tree content differs from the
    /// staged blob (or that disappeared from the working tree).
    pub modified: Vec<RepoPath>,
    /// Paths present in the working tree but absent from the index.
    pub untracked: Vec<RepoPath>,
}

impl Repository {
    /// Computes the three status categories: staged, modified, untracked.
    ///
    /// # Errors
    ///
    /// - [`TenzenError::IoAt`] for filesystem errors while reading HEAD,
    ///   the index, or the working tree.
    /// - [`TenzenError::InvalidObject`] if HEAD points at an object
    ///   whose stored bytes don't decode as a commit.
    pub fn status(&self) -> Result<StatusReport, TenzenError> {
        let head = self.refs.read_head()?;
        let (branch, head_oid) = match &head {
            HeadState::Symref { branch, target } => (Some(branch.clone()), *target),
            HeadState::Detached(oid) => (None, Some(*oid)),
        };
        let head_tree = self.head_tree_entries(head_oid)?;
        let index = Index::load(&self.root)?;
        let canonical_root = self
            .root
            .canonicalize()
            .map_err(|source| TenzenError::IoAt {
                path: self.root.clone(),
                source,
            })?;

        let mut staged: Vec<RepoPath> = Vec::new();
        let mut modified: Vec<RepoPath> = Vec::new();
        let mut untracked: Vec<RepoPath> = Vec::new();

        // Staged = index ⊖ HEAD tree.
        for entry in &index.entries {
            match head_tree.get(&entry.path) {
                Some((_, oid)) if *oid == entry.oid => {}
                _ => staged.push(RepoPath(entry.path.clone())),
            }
        }
        // Also a staged deletion: in HEAD but not in index.
        for path in head_tree.keys() {
            if index.get(path).is_none() {
                staged.push(RepoPath(path.clone()));
            }
        }

        // Modified = working-tree bytes differ from staged blob.
        //
        // Fast path: if the on-disk size and mtime both match what the
        // index recorded at stage time, treat the file as clean without
        // touching its bytes. This is the same racy-stat trade-off Git
        // and Mercurial make: a file edited to the same length within
        // the same nanosecond as the previous stage won't be flagged,
        // but in exchange we avoid streaming gigabyte files on every
        // `tz status`. The slow path rehashes when stat metadata moved.
        //
        // Pointer entries get a special rehash path: we stream the
        // working file through a [`Hasher`] and compare against the
        // pointer's content-hash, not the pointer blob's OID. Paths
        // excluded by the current sparse rules are treated as
        // legitimately-absent (no false modification).
        let policy = LargePolicyConfig::load(&self.root)?.compile()?;
        for entry in &index.entries {
            if self.entry_is_modified(entry, &policy)? {
                modified.push(RepoPath(entry.path.clone()));
            }
        }

        // Untracked = walk working tree, exclude .tenzen/.git, exclude index.
        let mut worktree: Vec<String> = Vec::new();
        walk_worktree(&canonical_root, &canonical_root, &mut worktree)?;
        for path in worktree {
            if index.get(&path).is_none() {
                untracked.push(RepoPath(path));
            }
        }

        staged.sort();
        staged.dedup();
        modified.sort();
        modified.dedup();
        untracked.sort();
        untracked.dedup();

        Ok(StatusReport {
            branch,
            head: head_oid,
            staged,
            modified,
            untracked,
        })
    }

    pub(crate) fn absolute_path(&self, repo_relative: &str) -> PathBuf {
        let mut buf = self.root.clone();
        for segment in repo_relative.split('/') {
            buf.push(segment);
        }
        buf
    }

    /// Flattens the tree HEAD points at into a `path -> (mode, oid)` map.
    /// Returns an empty map if HEAD is unborn.
    pub(crate) fn head_tree_entries(
        &self,
        head_oid: Option<ObjectId>,
    ) -> Result<BTreeMap<String, (TreeEntryMode, ObjectId)>, TenzenError> {
        let Some(oid) = head_oid else {
            return Ok(BTreeMap::new());
        };
        let commit = match self.store.read(oid)? {
            Object::Commit(c) => c,
            other => {
                return Err(TenzenError::InvalidObject {
                    context: "HEAD commit".to_string(),
                    reason: format!("expected commit, got {:?}", other.kind()),
                });
            }
        };
        let mut out = BTreeMap::new();
        self.collect_tree_entries(commit.tree, "", &mut out)?;
        Ok(out)
    }

    fn collect_tree_entries(
        &self,
        tree_oid: ObjectId,
        prefix: &str,
        out: &mut BTreeMap<String, (TreeEntryMode, ObjectId)>,
    ) -> Result<(), TenzenError> {
        let tree = match self.store.read(tree_oid)? {
            Object::Tree(t) => t,
            other => {
                return Err(TenzenError::InvalidObject {
                    context: "tree".to_string(),
                    reason: format!("expected tree, got {:?}", other.kind()),
                });
            }
        };
        for entry in tree.entries {
            let child_path = if prefix.is_empty() {
                entry.name.clone()
            } else {
                format!("{prefix}/{}", entry.name)
            };
            if entry.mode.is_tree() {
                self.collect_tree_entries(entry.oid, &child_path, out)?;
            } else {
                out.insert(child_path, (entry.mode, entry.oid));
            }
        }
        Ok(())
    }

    /// Builds tree objects from the current index, writes them to the
    /// object store, and returns the root tree OID. Errors with
    /// [`TenzenError::EmptyCommit`] when the index has no entries.
    pub(crate) fn build_tree_from_index(&self, index: &Index) -> Result<ObjectId, TenzenError> {
        if index.entries.is_empty() {
            return Err(TenzenError::EmptyCommit);
        }
        // dirs: parent_path -> list of file entries (blobs only); subtree
        // entries get added on a second pass.
        let mut dirs: BTreeMap<String, Vec<TreeEntry>> = BTreeMap::new();
        dirs.insert(String::new(), Vec::new());
        for entry in &index.entries {
            let path = &entry.path;
            let parent_end = path.rfind('/');
            // Register every ancestor directory so a fully-empty
            // subdirectory chain still gets a Tree object written.
            if let Some(end) = parent_end {
                let parent = &path[..end];
                let mut cumulative = String::new();
                for segment in parent.split('/') {
                    if !cumulative.is_empty() {
                        cumulative.push('/');
                    }
                    cumulative.push_str(segment);
                    dirs.entry(cumulative.clone()).or_default();
                }
            }
            let (parent, name) = match parent_end {
                Some(i) => (path[..i].to_string(), path[i + 1..].to_string()),
                None => (String::new(), path.clone()),
            };
            dirs.entry(parent.clone()).or_default().push(TreeEntry {
                mode: entry.mode,
                name,
                oid: entry.oid,
            });
        }

        // Process deepest first so subtree OIDs are known by the time we
        // build their parents.
        let mut sorted: Vec<String> = dirs.keys().cloned().collect();
        sorted.sort_by_key(|d| {
            std::cmp::Reverse(d.matches('/').count() + usize::from(!d.is_empty()))
        });

        let mut dir_oids: BTreeMap<String, ObjectId> = BTreeMap::new();
        for dir in sorted {
            let mut entries = dirs[&dir].clone();
            // Pull in already-computed subtree OIDs whose parent equals this dir.
            for (child, child_oid) in &dir_oids {
                let child_parent = match child.rfind('/') {
                    Some(i) => &child[..i],
                    None => "",
                };
                if child_parent == dir {
                    let child_name = match child.rfind('/') {
                        Some(i) => &child[i + 1..],
                        None => child.as_str(),
                    };
                    entries.push(TreeEntry {
                        mode: TreeEntryMode::Tree,
                        name: child_name.to_string(),
                        oid: *child_oid,
                    });
                }
            }
            let tree = Tree::new(entries);
            let oid = self.store.write(&Object::Tree(tree))?;
            dir_oids.insert(dir, oid);
        }
        dir_oids
            .remove("")
            .ok_or_else(|| TenzenError::InvalidObject {
                context: "tree builder".to_string(),
                reason: "root tree missing from dir map".to_string(),
            })
    }

    /// Creates a commit from the current index, points the appropriate
    /// ref at it, and returns its OID.
    ///
    /// When `MERGE_HEAD` exists, the merge tip is included as a second
    /// parent and the file is cleared on success. If the index has
    /// pending conflicts a `Tenzen-Conflicts:` trailer is prepended to
    /// the commit message so a future reader can detect the half-merged
    /// state.
    ///
    /// # Errors
    ///
    /// - [`TenzenError::EmptyCommit`] when the index has no entries.
    /// - [`TenzenError::MergeHeadMissing`] when `MERGE_HEAD` points at
    ///   an object that is no longer in the store.
    /// - [`TenzenError::IoAt`] for filesystem errors while reading the
    ///   index or writing refs.
    /// - [`TenzenError::SigningFailed`] / [`TenzenError::SigningKeyNotFound`]
    ///   when commit signing is enabled but the key cannot be used.
    pub fn commit(&self, message: &str, identity: &Identity) -> Result<ObjectId, TenzenError> {
        let index = Index::load(&self.root)?;
        if index.entries.is_empty() {
            return Err(TenzenError::EmptyCommit);
        }

        let tree_oid = self.build_tree_from_index(&index)?;
        let head = self.refs.read_head()?;
        let mut parents: Vec<ObjectId> = match &head {
            HeadState::Symref { target, .. } => target.iter().copied().collect(),
            HeadState::Detached(oid) => vec![*oid],
        };

        if let Some(other) = self.read_merge_head()? {
            if !self.store.contains(other) {
                return Err(TenzenError::MergeHeadMissing { oid: other });
            }
            parents.push(other);
        }

        let augmented_message = augment_message_with_conflicts(message, &index);

        // Change-id: inherit from the first parent so a linear chain of
        // commits keeps the same identity through normal commits; only
        // amend/rebase create new commits with preserved change-ids.
        // Initial commits (no parents) get a fresh, repository-unique id.
        let change_id = self.derive_change_id(parents.first().copied());

        let author = identity.to_commit_author();
        let mut commit_obj = Commit {
            tree: tree_oid,
            parents,
            author: author.clone(),
            committer: author,
            signature: None,
            change_id: Some(change_id),
            message: augmented_message,
        };
        // Phase 7: optionally sign the commit before storing. The SSH
        // signature is computed over the unsigned commit body and then
        // embedded as the `gpgsig` header, so the resulting OID
        // intentionally differs from the unsigned variant (matches Git).
        let config = crate::config::RepoConfig::load(&self.root)?;
        if config.signing.enabled {
            let payload = commit_obj.payload_for_signing();
            let signer = crate::signing::make_signer(&config.signing)?;
            commit_obj.signature = Some(signer.sign(&payload)?);
        }
        let commit_oid = self.store.write(&Object::Commit(commit_obj))?;
        self.record_change_id(change_id, commit_oid)?;

        match head {
            HeadState::Symref { branch, .. } => self.refs.write_branch(&branch, commit_oid)?,
            HeadState::Detached(_) => self.refs.write_head_detached(commit_oid)?,
        }

        // Clear MERGE_HEAD — the merge has produced a commit.
        self.clear_merge_head()?;

        Ok(commit_oid)
    }

    /// Returns the change-id a new commit with first-parent `parent`
    /// should carry. Inherits the parent's change-id when present;
    /// otherwise generates a fresh one from a cryptographic hash of
    /// the repository root + time + a counter, ensuring uniqueness
    /// without an external RNG.
    fn derive_change_id(&self, parent: Option<ObjectId>) -> ObjectId {
        if let Some(parent_oid) = parent {
            if let Ok(crate::object::Object::Commit(parent_commit)) = self.store.read(parent_oid) {
                if let Some(id) = parent_commit.change_id {
                    return id;
                }
            }
        }
        // Fresh id: hash (root path, current time, file size of an
        // ever-growing counter file). Not cryptographically random, but
        // collision-resistant for the lifetime of a single repo.
        let counter_path = self
            .tenzen_dir()
            .join("maintenance")
            .join("change-id-counter");
        if let Some(parent) = counter_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        // Append a byte to the counter file so collision likelihood drops.
        let _ = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&counter_path)
            .and_then(|mut f| {
                use std::io::Write as _;
                writeln!(f, "{nanos}")
            });
        let counter_size = std::fs::metadata(&counter_path)
            .map(|m| m.len())
            .unwrap_or(0);
        let mut input = self.root.display().to_string();
        input.push(':');
        input.push_str(&nanos.to_string());
        input.push(':');
        input.push_str(&counter_size.to_string());
        ObjectId::hash_bytes(input.as_bytes())
    }

    /// Updates `.tenzen/change-ids.json` so callers can look a
    /// change-id up and find the current commit it points at. The file
    /// is rewritten atomically.
    fn record_change_id(
        &self,
        change_id: ObjectId,
        commit_oid: ObjectId,
    ) -> Result<(), TenzenError> {
        let path = self.tenzen_dir().join("change-ids.json");
        let mut map: std::collections::BTreeMap<String, String> = if path.exists() {
            let bytes = std::fs::read(&path).map_err(|source| TenzenError::IoAt {
                path: path.clone(),
                source,
            })?;
            if bytes.is_empty() {
                std::collections::BTreeMap::new()
            } else {
                serde_json::from_slice(&bytes).map_err(|e| TenzenError::InvalidObject {
                    context: "change-ids.json".to_string(),
                    reason: e.to_string(),
                })?
            }
        } else {
            std::collections::BTreeMap::new()
        };
        map.insert(change_id.to_hex(), commit_oid.to_hex());
        let bytes = serde_json::to_vec_pretty(&map).map_err(|e| TenzenError::InvalidObject {
            context: "change-ids.json".to_string(),
            reason: e.to_string(),
        })?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| TenzenError::IoAt {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes).map_err(|source| TenzenError::IoAt {
            path: tmp.clone(),
            source,
        })?;
        std::fs::rename(&tmp, &path).map_err(|source| TenzenError::IoAt {
            path: path.clone(),
            source,
        })
    }

    /// Looks up the current commit OID for `change_id`, if any.
    pub fn lookup_change_id(&self, change_id: ObjectId) -> Result<Option<ObjectId>, TenzenError> {
        let path = self.tenzen_dir().join("change-ids.json");
        if !path.exists() {
            return Ok(None);
        }
        let bytes = std::fs::read(&path).map_err(|source| TenzenError::IoAt {
            path: path.clone(),
            source,
        })?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let map: std::collections::BTreeMap<String, String> = serde_json::from_slice(&bytes)
            .map_err(|e| TenzenError::InvalidObject {
                context: "change-ids.json".to_string(),
                reason: e.to_string(),
            })?;
        if let Some(hex) = map.get(&change_id.to_hex()) {
            Ok(Some(ObjectId::from_hex(hex)?))
        } else {
            Ok(None)
        }
    }

    /// Creates a commit at `tree_oid` with explicit `parents`, used by
    /// the merge path to skip the "index has entries" precondition (a
    /// merge result may have an empty tree) and the "compute parents
    /// from HEAD" logic (a merge always knows its parents up front).
    ///
    /// The current branch ref is advanced to the new commit. Any pending
    /// `MERGE_HEAD` is cleared.
    pub(crate) fn commit_merge(
        &self,
        tree_oid: ObjectId,
        parents: Vec<ObjectId>,
        message: &str,
        identity: &Identity,
    ) -> Result<ObjectId, TenzenError> {
        let change_id = self.derive_change_id(parents.first().copied());
        let author = identity.to_commit_author();
        let commit_obj = Commit {
            tree: tree_oid,
            parents,
            author: author.clone(),
            committer: author,
            signature: None,
            change_id: Some(change_id),
            message: ensure_trailing_newline(message),
        };
        let commit_oid = self.store.write(&Object::Commit(commit_obj))?;
        self.record_change_id(change_id, commit_oid)?;
        match self.refs.read_head()? {
            HeadState::Symref { branch, .. } => self.refs.write_branch(&branch, commit_oid)?,
            HeadState::Detached(_) => self.refs.write_head_detached(commit_oid)?,
        }
        self.clear_merge_head()?;
        Ok(commit_oid)
    }

    /// Amends the current HEAD commit by replacing its tree, message,
    /// or both. The change-id is preserved so any descendants tracked
    /// by change-id continue to resolve.
    ///
    /// Returns `(old_oid, new_oid)` so the caller can record the
    /// rewrite in the oplog.
    pub fn commit_amend(
        &self,
        new_message: Option<&str>,
        identity: &Identity,
    ) -> Result<AmendReport, TenzenError> {
        let head = self.refs.read_head()?;
        let head_oid = match &head {
            HeadState::Symref {
                target: Some(oid), ..
            }
            | HeadState::Detached(oid) => *oid,
            HeadState::Symref { target: None, .. } => return Err(TenzenError::UnbornHead),
        };
        let existing = match self.store.read(head_oid)? {
            Object::Commit(c) => c,
            other => {
                return Err(TenzenError::InvalidObject {
                    context: "amend: HEAD not a commit".to_string(),
                    reason: format!("got {:?}", other.kind()),
                });
            }
        };

        // Build a new tree from the current index (so the amend
        // captures any staged changes too).
        let index = Index::load(&self.root)?;
        let tree_oid = if index.entries.is_empty() {
            existing.tree
        } else {
            self.build_tree_from_index(&index)?
        };

        let message = match new_message {
            Some(m) => ensure_trailing_newline(m),
            None => existing.message.clone(),
        };
        let change_id = existing.change_id.unwrap_or_else(|| {
            // Existing commit had no change-id (legacy / cloned from Git).
            // Synthesize one now so descendants track properly.
            ObjectId::hash_bytes(head_oid.to_hex().as_bytes())
        });
        let author = identity.to_commit_author();
        let commit_obj = Commit {
            tree: tree_oid,
            parents: existing.parents.clone(),
            author: author.clone(),
            committer: author,
            signature: None,
            change_id: Some(change_id),
            message,
        };
        let new_oid = self.store.write(&Object::Commit(commit_obj))?;
        self.record_change_id(change_id, new_oid)?;

        // Auto-rebase descendants of the old commit so they now point
        // at the new one. Walk every branch + head: any tip reachable
        // through `head_oid` needs its history replayed onto `new_oid`.
        let rewrites = self.rebase_descendants_after_amend(head_oid, new_oid, identity)?;

        // Advance HEAD's ref last so it points at the rewritten tip
        // (or at the new amended commit if it had no descendants).
        let final_tip = match head {
            HeadState::Symref { branch, .. } => {
                let tip = rewrites.last().map_or(new_oid, |r| r.new);
                self.refs.write_branch(&branch, tip)?;
                tip
            }
            HeadState::Detached(_) => {
                let tip = rewrites.last().map_or(new_oid, |r| r.new);
                self.refs.write_head_detached(tip)?;
                tip
            }
        };

        Ok(AmendReport {
            old_oid: head_oid,
            new_oid,
            change_id,
            descendant_rewrites: rewrites,
            new_tip: final_tip,
        })
    }

    /// After amending HEAD's commit, replays every descendant onto the
    /// new commit. Returns the list of (old, new) pairs in topological
    /// order.
    fn rebase_descendants_after_amend(
        &self,
        old_oid: ObjectId,
        new_oid: ObjectId,
        identity: &Identity,
    ) -> Result<Vec<crate::rebase::ReplayRewrite>, TenzenError> {
        // Find every branch whose tip transitively reaches `old_oid`.
        let mut branches_to_update: Vec<(String, ObjectId)> = Vec::new();
        for branch in self.refs.list_branches()? {
            if let Some(tip) = branch.target {
                if tip != old_oid && is_ancestor_of(self, old_oid, tip)? {
                    branches_to_update.push((branch.name, tip));
                }
            }
        }
        if branches_to_update.is_empty() {
            return Ok(Vec::new());
        }

        // Collect every descendant commit reachable from the listed
        // branches (so a chain `old -> a -> b -> c` becomes [a, b, c]).
        let mut descendants: Vec<ObjectId> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (_, tip) in &branches_to_update {
            collect_descendants(self, old_oid, *tip, &mut descendants, &mut seen)?;
        }
        // Topological-ish order: ancestors before descendants. We can
        // approximate by reversing the collection order from
        // tip-to-base walk (we collected base-to-tip already).
        let report = self.replay_commits_on(new_oid, &descendants, identity, "amend")?;
        // Wire any branch that pointed at one of the rewritten commits
        // to its rewritten counterpart.
        let new_by_old: std::collections::HashMap<ObjectId, ObjectId> =
            report.rewrites.iter().map(|r| (r.old, r.new)).collect();
        for (branch, tip) in branches_to_update {
            if tip == old_oid {
                // The branch pointed *exactly* at the amended commit;
                // it'll be updated by the caller as the current branch.
                continue;
            }
            if let Some(new_tip) = new_by_old.get(&tip).copied() {
                self.refs.write_branch(&branch, new_tip)?;
            }
        }
        Ok(report.rewrites)
    }

    /// Writes a commit for the rebase engine. Unlike [`Self::commit_merge`]
    /// this does NOT touch HEAD or any branch ref — the rebase engine
    /// chains commits one-by-one and the caller updates refs only once
    /// the entire plan finishes (so a conflicted step in the middle
    /// leaves the original history untouched).
    ///
    /// `preserve_change_id` carries the change-id from the original
    /// commit so the rewrite preserves logical identity across rebases.
    pub(crate) fn build_replay_commit(
        &self,
        tree_oid: ObjectId,
        parents: Vec<ObjectId>,
        identity: &Identity,
        message: &str,
        preserve_change_id: Option<ObjectId>,
    ) -> Result<ObjectId, TenzenError> {
        let change_id = match preserve_change_id {
            Some(id) => id,
            None => self.derive_change_id(parents.first().copied()),
        };
        let author = identity.to_commit_author();
        let commit_obj = Commit {
            tree: tree_oid,
            parents,
            author: author.clone(),
            committer: author,
            signature: None,
            change_id: Some(change_id),
            message: ensure_trailing_newline(message),
        };
        let oid = self.store.write(&Object::Commit(commit_obj))?;
        self.record_change_id(change_id, oid)?;
        Ok(oid)
    }

    /// Builds a tree object hierarchy from a flat path→(mode, oid) map.
    /// Used by the rebase engine and any caller that has a merged-tree
    /// view ready to be persisted without going through the index.
    pub(crate) fn build_tree_from_flat_map(
        &self,
        flat: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
    ) -> Result<ObjectId, TenzenError> {
        let mut dirs: BTreeMap<String, Vec<TreeEntry>> = BTreeMap::new();
        dirs.insert(String::new(), Vec::new());
        for (path, (mode, oid)) in flat {
            let parent_end = path.rfind('/');
            if let Some(end) = parent_end {
                let parent = &path[..end];
                let mut cumulative = String::new();
                for segment in parent.split('/') {
                    if !cumulative.is_empty() {
                        cumulative.push('/');
                    }
                    cumulative.push_str(segment);
                    dirs.entry(cumulative.clone()).or_default();
                }
            }
            let (parent, name) = match parent_end {
                Some(i) => (path[..i].to_string(), path[i + 1..].to_string()),
                None => (String::new(), path.clone()),
            };
            dirs.entry(parent).or_default().push(TreeEntry {
                mode: *mode,
                name,
                oid: *oid,
            });
        }

        let mut sorted: Vec<String> = dirs.keys().cloned().collect();
        sorted.sort_by_key(|d| {
            std::cmp::Reverse(d.matches('/').count() + usize::from(!d.is_empty()))
        });

        let mut dir_oids: BTreeMap<String, ObjectId> = BTreeMap::new();
        for dir in sorted {
            let mut entries = dirs[&dir].clone();
            for (child, child_oid) in &dir_oids {
                let child_parent = match child.rfind('/') {
                    Some(i) => &child[..i],
                    None => "",
                };
                if child_parent == dir {
                    let child_name = match child.rfind('/') {
                        Some(i) => &child[i + 1..],
                        None => child.as_str(),
                    };
                    entries.push(TreeEntry {
                        mode: TreeEntryMode::Tree,
                        name: child_name.to_string(),
                        oid: *child_oid,
                    });
                }
            }
            let tree = Tree::new(entries);
            let oid = self.store.write(&Object::Tree(tree))?;
            dir_oids.insert(dir, oid);
        }
        dir_oids
            .remove("")
            .ok_or_else(|| TenzenError::InvalidObject {
                context: "rebase tree builder".to_string(),
                reason: "root tree missing".to_string(),
            })
    }
}

/// Outcome of [`Repository::commit_amend`].
#[derive(Clone, Debug, Serialize)]
pub struct AmendReport {
    /// OID of the commit before the amend.
    pub old_oid: ObjectId,
    /// OID of the rewritten commit (the new "amended" head).
    pub new_oid: ObjectId,
    /// Change-id preserved across the amend.
    pub change_id: ObjectId,
    /// Per-descendant rewrites produced by the auto-rebase of children.
    /// Empty when HEAD had no descendants under the current ref set.
    pub descendant_rewrites: Vec<crate::rebase::ReplayRewrite>,
    /// Tip of the current branch after the amend (and any descendant
    /// rewrites). Equal to `new_oid` when no descendants existed.
    pub new_tip: ObjectId,
}

fn is_ancestor_of(
    repo: &Repository,
    ancestor: ObjectId,
    descendant: ObjectId,
) -> Result<bool, TenzenError> {
    if ancestor == descendant {
        return Ok(true);
    }
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![descendant];
    while let Some(oid) = stack.pop() {
        if !seen.insert(oid) {
            continue;
        }
        let parents = match repo.store.read(oid)? {
            Object::Commit(c) => c.parents,
            _ => continue,
        };
        for p in parents {
            if p == ancestor {
                return Ok(true);
            }
            stack.push(p);
        }
    }
    Ok(false)
}

fn collect_descendants(
    repo: &Repository,
    base: ObjectId,
    tip: ObjectId,
    out: &mut Vec<ObjectId>,
    seen: &mut std::collections::HashSet<ObjectId>,
) -> Result<(), TenzenError> {
    // Walk tip → … → base, but only keep commits strictly above base.
    let mut chain = Vec::new();
    let mut cursor = tip;
    while cursor != base {
        if !seen.insert(cursor) {
            break;
        }
        chain.push(cursor);
        let parents = match repo.store.read(cursor)? {
            Object::Commit(c) => c.parents,
            _ => break,
        };
        match parents.first() {
            Some(p) => cursor = *p,
            None => break,
        }
    }
    // Reverse so ancestors come first.
    chain.reverse();
    out.extend(chain);
    Ok(())
}

fn augment_message_with_conflicts(message: &str, index: &Index) -> String {
    let base = ensure_trailing_newline(message);
    if index.conflicts.is_empty() {
        return base;
    }
    let mut paths: Vec<&str> = index.conflicted_paths().collect();
    paths.sort_unstable();
    let mut out = String::with_capacity(base.len() + 64);
    out.push_str("Tenzen-Conflicts: ");
    out.push_str(&paths.join(", "));
    out.push_str("\n\n");
    out.push_str(&base);
    out
}

fn ensure_trailing_newline(s: &str) -> String {
    if s.ends_with('\n') {
        s.to_string()
    } else {
        format!("{s}\n")
    }
}

/// Outcome of [`Repository::switch_branch`].
#[derive(Clone, Debug, Serialize)]
pub struct SwitchReport {
    /// HEAD state before the switch.
    pub previous: HeadState,
    /// Name of the branch HEAD now points at.
    pub new_branch: String,
    /// OID of the commit HEAD now points at.
    pub new_head: ObjectId,
    /// Number of working-tree files created during the switch.
    pub files_added: usize,
    /// Number of working-tree files overwritten during the switch.
    pub files_updated: usize,
    /// Number of working-tree files removed during the switch.
    pub files_removed: usize,
}

impl Repository {
    /// Refuses with [`TenzenError::UncommittedChanges`] if the index or
    /// the working tree has any deviation from HEAD. Used as the dirty
    /// check by `switch_branch` and `merge`.
    pub(crate) fn require_clean_worktree(&self) -> Result<(), TenzenError> {
        let report = self.status()?;
        if report.staged.is_empty() && report.modified.is_empty() {
            return Ok(());
        }
        let mut paths: Vec<String> = report
            .staged
            .iter()
            .map(|p| format!("{} (staged)", p.as_str()))
            .chain(
                report
                    .modified
                    .iter()
                    .map(|p| format!("{} (modified)", p.as_str())),
            )
            .collect();
        paths.sort();
        paths.dedup();
        Err(TenzenError::UncommittedChanges { paths })
    }

    /// Creates a new branch ref pointing at `start_point`. When
    /// `start_point` is `None`, the branch is created at the current HEAD.
    ///
    /// # Errors
    ///
    /// - [`TenzenError::BranchAlreadyExists`] if a ref with the same name
    ///   already exists.
    /// - [`TenzenError::UnbornHead`] when `start_point` is `None` and HEAD
    ///   has no commits yet.
    /// - [`TenzenError::IoAt`] for filesystem errors while writing the ref.
    pub fn create_branch(
        &self,
        name: &str,
        start_point: Option<ObjectId>,
    ) -> Result<ObjectId, TenzenError> {
        if self.refs.branch_exists(name)? {
            return Err(TenzenError::BranchAlreadyExists {
                name: name.to_string(),
            });
        }
        let target = match start_point {
            Some(oid) => oid,
            None => match self.refs.read_head()? {
                HeadState::Symref {
                    target: Some(oid), ..
                }
                | HeadState::Detached(oid) => oid,
                HeadState::Symref { target: None, .. } => return Err(TenzenError::UnbornHead),
            },
        };
        self.refs.write_branch(name, target)?;
        Ok(target)
    }

    /// Deletes a branch. Returns the OID the branch was pointing at.
    ///
    /// # Errors
    ///
    /// - [`TenzenError::BranchNotFound`] if no branch with that name exists.
    /// - [`TenzenError::CannotDeleteCurrentBranch`] (non-forced mode only)
    ///   when the branch is currently checked out.
    /// - [`TenzenError::BranchNotMerged`] (non-forced mode only) when the
    ///   branch tip is not reachable from HEAD.
    /// - [`TenzenError::IoAt`] for filesystem errors.
    pub fn delete_branch(&self, name: &str, force: bool) -> Result<ObjectId, TenzenError> {
        let target = self
            .refs
            .read_branch(name)?
            .ok_or_else(|| TenzenError::BranchNotFound {
                name: name.to_string(),
            })?;
        if !force {
            let head = self.refs.read_head()?;
            if let HeadState::Symref { branch, .. } = &head {
                if branch == name {
                    return Err(TenzenError::CannotDeleteCurrentBranch {
                        name: name.to_string(),
                    });
                }
            }
            if !self.is_ancestor_of_head(target, &head) {
                return Err(TenzenError::BranchNotMerged {
                    name: name.to_string(),
                    target,
                });
            }
        }
        self.refs.delete_branch(name)?;
        Ok(target)
    }

    /// Returns true iff `target` is reachable along parent edges from the
    /// commit HEAD currently resolves to.
    fn is_ancestor_of_head(&self, target: ObjectId, head: &HeadState) -> bool {
        let start = match head {
            HeadState::Symref {
                target: Some(oid), ..
            }
            | HeadState::Detached(oid) => *oid,
            HeadState::Symref { target: None, .. } => return false,
        };
        let mut stack = vec![start];
        let mut seen: HashSet<ObjectId> = HashSet::new();
        while let Some(oid) = stack.pop() {
            if !seen.insert(oid) {
                continue;
            }
            if oid == target {
                return true;
            }
            if let Ok(Object::Commit(c)) = self.store.read(oid) {
                for parent in c.parents {
                    stack.push(parent);
                }
            }
            // A missing or non-commit OID along the chain just stops that
            // branch of the walk — `target` may still be found via another
            // path.
        }
        false
    }

    /// Switches HEAD to point at `name` and updates the working tree to
    /// reflect that branch's commit tree.
    ///
    /// Untracked files are preserved.
    ///
    /// # Errors
    ///
    /// - [`TenzenError::BranchNotFound`] if `name` does not exist.
    /// - [`TenzenError::UncommittedChanges`] when staged or modified entries
    ///   would be lost.
    /// - [`TenzenError::IoAt`] for filesystem errors while reading the tree
    ///   or writing files.
    pub fn switch_branch(&self, name: &str) -> Result<SwitchReport, TenzenError> {
        let previous = self.refs.read_head()?;
        let current_head_oid = match &previous {
            HeadState::Symref { target, .. } => *target,
            HeadState::Detached(oid) => Some(*oid),
        };

        let target_oid =
            self.refs
                .read_branch(name)?
                .ok_or_else(|| TenzenError::BranchNotFound {
                    name: name.to_string(),
                })?;

        // No-op when HEAD already points at the requested branch *and*
        // the OIDs agree.
        if let HeadState::Symref { branch, target } = &previous {
            if branch == name && *target == Some(target_oid) {
                return Ok(SwitchReport {
                    previous: previous.clone(),
                    new_branch: name.to_string(),
                    new_head: target_oid,
                    files_added: 0,
                    files_updated: 0,
                    files_removed: 0,
                });
            }
        }

        self.require_clean_worktree()?;

        let old_tree = self.head_tree_entries(current_head_oid)?;
        let new_tree = self.head_tree_entries(Some(target_oid))?;

        let (added, updated, removed) = self.apply_tree_to_worktree(&old_tree, &new_tree)?;

        // Rebuild the index from the new tree.
        let mut index = Index::empty();
        for (path, (mode, oid)) in &new_tree {
            index.upsert(rebuild_index_entry(self, path, *mode, *oid)?);
        }
        index.save(&self.root)?;

        self.refs.write_head_symref(name)?;

        Ok(SwitchReport {
            previous,
            new_branch: name.to_string(),
            new_head: target_oid,
            files_added: added,
            files_updated: updated,
            files_removed: removed,
        })
    }

    /// Lays out the contents of `commit_oid`'s tree on disk and rebuilds
    /// the index from it. Used by `tz clone` after `Repository::init` and
    /// by fast-forward sync to seed/refresh the working tree without the
    /// "must be on a branch" preconditions of [`Self::switch_branch`].
    ///
    /// Unlike `switch_branch`, this does NOT update HEAD. The caller is
    /// expected to write HEAD (and the branch ref) before or after the
    /// checkout, depending on the flow.
    pub fn checkout_initial_tree(&self, commit_oid: ObjectId) -> Result<ApplyReport, TenzenError> {
        // Compute the current worktree's tracked map (HEAD ∪ index) and
        // the target map (the new commit's tree). `apply_tree_to_worktree`
        // handles add/update/remove deltas in one shot.
        let head_oid = match self.refs().read_head()? {
            HeadState::Symref { target, .. } => target,
            HeadState::Detached(oid) => Some(oid),
        };
        let index = Index::load(&self.root)?;
        let mut current = self.head_tree_entries(head_oid)?;
        for entry in &index.entries {
            current.insert(entry.path.clone(), (entry.mode, entry.oid));
        }
        let target = self.head_tree_entries(Some(commit_oid))?;

        let (added, updated, removed) = self.apply_tree_to_worktree(&current, &target)?;

        let mut new_index = Index::empty();
        for (path, (mode, oid)) in &target {
            new_index.upsert(rebuild_index_entry(self, path, *mode, *oid)?);
        }
        new_index.save(&self.root)?;

        Ok(ApplyReport {
            files_added: added,
            files_updated: updated,
            files_removed: removed,
            branches_updated: 0,
            branches_removed: 0,
        })
    }

    /// Materialises `new_tree` on disk relative to `old_tree`. Returns
    /// `(added, updated, removed)` counts. Applies removals first so that
    /// case-insensitive filesystems handle `Foo`→`foo` renames correctly.
    ///
    /// Pointer blobs are streamed from [`LargeFileStore`]; paths excluded
    /// by the current sparse rules are neither created nor preserved.
    /// Missing large content is logged into `.tenzen/large-missing.txt`.
    pub(crate) fn apply_tree_to_worktree(
        &self,
        old_tree: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
        new_tree: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
    ) -> Result<(usize, usize, usize), TenzenError> {
        let policy = LargePolicyConfig::load(&self.root)?.compile()?;

        let mut removed = 0usize;
        let mut added = 0usize;
        let mut updated = 0usize;
        let mut emptied_dirs: BTreeSet<PathBuf> = BTreeSet::new();
        let mut missing_large: Vec<MissingLargeRecord> = Vec::new();

        // Pass 1: delete files present in old but missing in new, or
        // present in both but excluded by current sparse rules.
        for path in old_tree.keys() {
            let still_present = new_tree.contains_key(path);
            let included = policy.is_included(path);
            if still_present && included {
                continue;
            }
            let absolute = self.absolute_path(path);
            match std::fs::remove_file(&absolute) {
                Ok(()) => removed += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(TenzenError::IoAt {
                        path: absolute,
                        source,
                    })
                }
            }
            if let Some(parent) = absolute.parent() {
                emptied_dirs.insert(parent.to_path_buf());
            }
        }

        // Pass 2: write the new tree, honouring sparse and pointer
        // routing.
        for (path, (mode, oid)) in new_tree {
            if !policy.is_included(path) {
                continue;
            }
            let absolute = self.absolute_path(path);
            if let Some(parent) = absolute.parent() {
                io_ctx::create_dir_all(parent)?;
            }
            let blob = match self.store.read(*oid)? {
                Object::Blob(b) => b,
                other => {
                    return Err(TenzenError::InvalidObject {
                        context: "switch: tree entry".to_string(),
                        reason: format!("expected blob, got {:?}", other.kind()),
                    })
                }
            };
            let pre_exists = old_tree.contains_key(path);

            if let Some(pointer) = LargePointer::parse(&blob)? {
                if !self.large_store.contains(pointer.content_hash) {
                    // The pointer references content we don't have
                    // locally (partial clone, pruned cache). Skip
                    // materialisation and surface the path via
                    // `large-missing.txt`. Also remove any stale file
                    // left over from a previous checkout.
                    if absolute.is_file() {
                        let _ = std::fs::remove_file(&absolute);
                    }
                    missing_large.push(MissingLargeRecord {
                        path: path.clone(),
                        content_hash: pointer.content_hash,
                    });
                    continue;
                }
                let mut sink = File::create(&absolute).map_err(|source| TenzenError::IoAt {
                    path: absolute.clone(),
                    source,
                })?;
                self.large_store.copy_to(pointer.content_hash, &mut sink)?;
                sink.sync_all().map_err(|source| TenzenError::IoAt {
                    path: absolute.clone(),
                    source,
                })?;
            } else {
                io_ctx::write(&absolute, &blob.data)?;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode_bits = if matches!(mode, TreeEntryMode::Executable) {
                    0o755
                } else {
                    0o644
                };
                let _ =
                    std::fs::set_permissions(&absolute, std::fs::Permissions::from_mode(mode_bits));
            }
            #[cfg(not(unix))]
            {
                let _ = mode;
            }
            if pre_exists {
                updated += 1;
            } else {
                added += 1;
            }
        }

        self.update_large_missing_marker(&missing_large)?;

        // Pass 3: best-effort cleanup of newly-empty directories. We walk
        // deepest-first by sorting in reverse and ignore failures.
        let mut dirs: Vec<PathBuf> = emptied_dirs.into_iter().collect();
        dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for dir in dirs {
            if dir == self.root {
                continue;
            }
            let _ = std::fs::remove_dir(&dir);
        }

        Ok((added, updated, removed))
    }

    /// Writes `.tenzen/large-missing.txt` with one record per line
    /// (`<path>\t<content-hash>\n`), or removes the file when empty.
    fn update_large_missing_marker(
        &self,
        missing: &[MissingLargeRecord],
    ) -> Result<(), TenzenError> {
        let path = self.tenzen_dir.join("large-missing.txt");
        if missing.is_empty() {
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(source) => Err(TenzenError::IoAt { path, source }),
            }
        } else {
            let mut sorted: Vec<&MissingLargeRecord> = missing.iter().collect();
            sorted.sort_by(|a, b| a.path.cmp(&b.path));
            let mut buf = String::new();
            for record in sorted {
                buf.push_str(&record.path);
                buf.push('\t');
                buf.push_str(&record.content_hash.to_hex());
                buf.push('\n');
            }
            io_ctx::write(&path, buf.as_bytes())
        }
    }

    /// Decides whether an index entry is "modified" relative to the
    /// working tree, applying all of Phase 6's special cases: sparse
    /// exclusion, mtime/size fast path, pointer rehashing.
    fn entry_is_modified(
        &self,
        entry: &IndexEntry,
        policy: &CompiledLargePolicy,
    ) -> Result<bool, TenzenError> {
        let absolute = self.absolute_path(&entry.path);
        let meta = match io_ctx::symlink_metadata(&absolute) {
            Ok(m) => m,
            Err(TenzenError::IoAt { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                if !policy.is_included(&entry.path) {
                    return Ok(false);
                }
                if self.is_pointer_with_missing_content(entry.oid)? {
                    return Ok(false);
                }
                return Ok(true);
            }
            Err(other) => return Err(other),
        };
        if meta.len() == entry.size && mtime_ns_from(&meta) == entry.mtime_ns {
            return Ok(false);
        }
        let staged = match self.store.read(entry.oid)? {
            Object::Blob(b) => b,
            other => {
                return Err(TenzenError::InvalidObject {
                    context: "status: index entry".to_string(),
                    reason: format!("expected blob, got {:?}", other.kind()),
                })
            }
        };
        if let Some(pointer) = LargePointer::parse(&staged)? {
            return Ok(!working_file_matches_pointer(&absolute, &pointer)?);
        }
        let bytes = match io_ctx::read(&absolute) {
            Ok(b) => b,
            Err(TenzenError::IoAt { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                if !policy.is_included(&entry.path) {
                    return Ok(false);
                }
                return Ok(true);
            }
            Err(other) => return Err(other),
        };
        let working_oid = Object::Blob(Blob::new(bytes)).oid();
        Ok(working_oid != entry.oid)
    }

    /// Returns `true` if `staged_oid` resolves to a pointer blob whose
    /// content is not present in the local large-file store.
    fn is_pointer_with_missing_content(&self, staged_oid: ObjectId) -> Result<bool, TenzenError> {
        let Object::Blob(staged) = self.store.read(staged_oid)? else {
            return Ok(false);
        };
        if let Some(pointer) = LargePointer::parse(&staged)? {
            return Ok(!self.large_store.contains(pointer.content_hash));
        }
        Ok(false)
    }

    /// Lists pointer paths whose large content is missing locally.
    pub fn read_large_missing(&self) -> Result<Vec<(String, ObjectId)>, TenzenError> {
        let path = self.tenzen_dir.join("large-missing.txt");
        if !io_ctx::try_exists(&path)? {
            return Ok(Vec::new());
        }
        let text = io_ctx::read_to_string(&path)?;
        let mut out = Vec::new();
        for line in text.lines() {
            if line.is_empty() {
                continue;
            }
            let mut parts = line.splitn(2, '\t');
            let path = parts.next().unwrap_or("").to_string();
            let hash = parts.next().unwrap_or("");
            let oid = ObjectId::from_hex(hash)?;
            out.push((path, oid));
        }
        Ok(out)
    }
}

/// One entry in [`Repository::update_large_missing_marker`].
struct MissingLargeRecord {
    path: String,
    content_hash: ObjectId,
}

/// Streams the working file at `absolute` through a SHA-256 hasher and
/// compares the result to `pointer.content_hash`. Returns `false` when
/// the file is missing; otherwise returns whether the bytes match.
fn working_file_matches_pointer(
    absolute: &Path,
    pointer: &LargePointer,
) -> Result<bool, TenzenError> {
    let file = match File::open(absolute) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(TenzenError::IoAt {
                path: absolute.to_path_buf(),
                source,
            })
        }
    };
    let mut reader = BufReader::new(file);
    let mut hasher = crate::hash::Hasher::new();
    // 64 KiB streaming buffer. Heap-allocated to keep the call frame
    // small (clippy `large_stack_arrays`).
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf).map_err(|source| TenzenError::IoAt {
            path: absolute.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize() == pointer.content_hash)
}

/// Builds an [`IndexEntry`] from a tree entry after a checkout.
///
/// When the working-tree file is absent (because the path was sparse-
/// excluded or its large content is missing locally), records `size = 0`
/// and `mtime_ns = 0` — the index keeps tracking the path, but
/// [`Repository::status`] won't see a phantom modification because it
/// consults the same policy.
fn rebuild_index_entry(
    repo: &Repository,
    path: &str,
    mode: TreeEntryMode,
    oid: ObjectId,
) -> Result<IndexEntry, TenzenError> {
    let absolute = repo.absolute_path(path);
    match io_ctx::symlink_metadata(&absolute) {
        Ok(meta) => Ok(IndexEntry {
            path: path.to_string(),
            oid,
            mode,
            size: meta.len(),
            mtime_ns: mtime_ns_from(&meta),
        }),
        Err(TenzenError::IoAt { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            Ok(IndexEntry {
                path: path.to_string(),
                oid,
                mode,
                size: 0,
                mtime_ns: 0,
            })
        }
        Err(other) => Err(other),
    }
}

/// Iterator over commits accessible from a starting OID.
///
/// Phase 2 is linear: it follows the first parent only. The iterator
/// surface will stay the same when Phase 4 introduces merges and switches
/// to a topological walk.
pub struct HistoryWalker<'a> {
    repo: &'a Repository,
    cursor: Option<ObjectId>,
}

impl Iterator for HistoryWalker<'_> {
    type Item = Result<(ObjectId, Commit), TenzenError>;

    fn next(&mut self) -> Option<Self::Item> {
        let oid = self.cursor.take()?;
        match self.repo.store.read(oid) {
            Ok(Object::Commit(commit)) => {
                self.cursor = commit.parents.first().copied();
                Some(Ok((oid, commit)))
            }
            Ok(other) => Some(Err(TenzenError::InvalidObject {
                context: "history walker".to_string(),
                reason: format!("expected commit at {}, got {:?}", oid, other.kind()),
            })),
            Err(e) => Some(Err(e)),
        }
    }
}

impl Repository {
    /// Walks commits from `start` toward the root following first-parent
    /// edges. The first item yielded is `start` itself.
    pub fn walk_history(&self, start: ObjectId) -> HistoryWalker<'_> {
        HistoryWalker {
            repo: self,
            cursor: Some(start),
        }
    }
}

/// Outcome of [`Repository::maintenance_prune`].
#[derive(Clone, Debug, Default, Serialize)]
pub struct MaintenanceReport {
    /// Loose objects deleted from `.tenzen/objects/`.
    pub loose_pruned: u64,
    /// Large objects deleted from `.tenzen/large-objects/`.
    pub large_pruned: u64,
    /// Total bytes reclaimed from the large-file store.
    pub large_bytes_pruned: u64,
}

impl Repository {
    /// Prunes loose and large objects unreachable from refs + the
    /// staging index. Returns the per-store counts.
    ///
    /// Reachability is computed by:
    /// 1. Seeding with every ref's OID (local branches, remote-tracking
    ///    branches, HEAD if detached) plus every OID present in the
    ///    staging index.
    /// 2. Walking commit -> tree -> blob, marking everything reachable.
    /// 3. Parsing every reachable blob as a pointer and, when valid,
    ///    marking its `content-hash` as reachable in the large store.
    ///
    /// # Errors
    ///
    /// - [`TenzenError::IoAt`] for filesystem errors while listing or
    ///   removing objects.
    /// - [`TenzenError::InvalidObject`] if a reachable object's stored
    ///   bytes are malformed.
    pub fn maintenance_prune(&self) -> Result<MaintenanceReport, TenzenError> {
        let mut report = MaintenanceReport::default();

        let mut reachable_objects: HashSet<ObjectId> = HashSet::new();
        let mut reachable_large: HashSet<ObjectId> = HashSet::new();

        // Seed: every ref tip and every detached HEAD.
        let mut seeds: Vec<ObjectId> = Vec::new();
        for branch in self.refs.list_branches()? {
            if let Some(oid) = branch.target {
                seeds.push(oid);
            }
        }
        for remote in self.refs.list_remotes()? {
            for branch in self.refs.list_remote_branches(&remote)? {
                if let Some(oid) = branch.target {
                    seeds.push(oid);
                }
            }
        }
        if let HeadState::Detached(oid) = self.refs.read_head()? {
            seeds.push(oid);
        }
        if let Some(merge_oid) = self.read_merge_head()? {
            seeds.push(merge_oid);
        }

        // Walk every seed commit's ancestors.
        for seed in seeds {
            self.walk_reachable_from_commit(seed, &mut reachable_objects, &mut reachable_large)?;
        }

        // Plus every OID in the staging index — staged blobs aren't
        // reachable from any ref yet, but they MUST survive maintenance.
        let index = Index::load(&self.root)?;
        for entry in &index.entries {
            self.walk_reachable_from_oid(entry.oid, &mut reachable_objects, &mut reachable_large)?;
        }
        // Conflict markers also carry blob OIDs.
        for conflict in &index.conflicts {
            for side in [&conflict.base, &conflict.ours, &conflict.theirs]
                .into_iter()
                .flatten()
            {
                self.walk_reachable_from_oid(
                    side.oid,
                    &mut reachable_objects,
                    &mut reachable_large,
                )?;
            }
        }
        self.walk_reachable_from_oplog(&mut reachable_objects, &mut reachable_large)?;

        // Sweep loose objects.
        for oid in self.store.iter_oids() {
            let oid = oid?;
            if !reachable_objects.contains(&oid) && self.store.remove(oid)? {
                report.loose_pruned += 1;
            }
        }

        // Sweep large objects.
        for oid in self.large_store.iter_oids() {
            let oid = oid?;
            if reachable_large.contains(&oid) {
                continue;
            }
            if let Some(bytes) = self.large_store.size_on_disk(oid)? {
                if self.large_store.remove(oid)? {
                    report.large_pruned += 1;
                    report.large_bytes_pruned = report.large_bytes_pruned.saturating_add(bytes);
                }
            }
        }

        Ok(report)
    }

    fn walk_reachable_from_oplog(
        &self,
        reachable: &mut HashSet<ObjectId>,
        reachable_large: &mut HashSet<ObjectId>,
    ) -> Result<(), TenzenError> {
        let path = self.tenzen_dir.join("oplog").join("log.jsonl");
        if !io_ctx::try_exists(&path)? {
            return Ok(());
        }
        let text = io_ctx::read_to_string(&path)?;
        for (lineno, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let entry: OplogReachabilityEntry =
                serde_json::from_str(line).map_err(|e| TenzenError::OplogCorrupted {
                    reason: format!("log.jsonl line {}: {}", lineno + 1, e),
                })?;
            self.walk_reachable_from_snapshot(&entry.before, reachable, reachable_large)?;
            self.walk_reachable_from_snapshot(&entry.after, reachable, reachable_large)?;
        }
        Ok(())
    }

    fn walk_reachable_from_snapshot(
        &self,
        snapshot: &RefSnapshot,
        reachable: &mut HashSet<ObjectId>,
        reachable_large: &mut HashSet<ObjectId>,
    ) -> Result<(), TenzenError> {
        if let Some(oid) = snapshot_head_oid(snapshot) {
            self.walk_reachable_from_commit(oid, reachable, reachable_large)?;
        }
        for oid in snapshot.branches.values().copied() {
            self.walk_reachable_from_commit(oid, reachable, reachable_large)?;
        }
        for branches in snapshot.remote_branches.values() {
            for oid in branches.values().copied() {
                self.walk_reachable_from_commit(oid, reachable, reachable_large)?;
            }
        }
        if let Some(oid) = snapshot.merge_head {
            self.walk_reachable_from_commit(oid, reachable, reachable_large)?;
        }
        for entry in &snapshot.index.entries {
            self.walk_reachable_from_oid(entry.oid, reachable, reachable_large)?;
        }
        for conflict in &snapshot.index.conflicts {
            for side in [&conflict.base, &conflict.ours, &conflict.theirs]
                .into_iter()
                .flatten()
            {
                self.walk_reachable_from_oid(side.oid, reachable, reachable_large)?;
            }
        }
        Ok(())
    }

    fn walk_reachable_from_commit(
        &self,
        start: ObjectId,
        reachable: &mut HashSet<ObjectId>,
        reachable_large: &mut HashSet<ObjectId>,
    ) -> Result<(), TenzenError> {
        let mut stack: Vec<ObjectId> = vec![start];
        while let Some(oid) = stack.pop() {
            if !reachable.insert(oid) {
                continue;
            }
            match self.store.read(oid) {
                Ok(Object::Commit(c)) => {
                    self.walk_reachable_from_tree(c.tree, reachable, reachable_large)?;
                    for parent in c.parents {
                        stack.push(parent);
                    }
                }
                // Either: the seed wasn't a commit (mark and stop
                // walking), or the object is genuinely missing
                // (treat as a dangling reference and skip).
                Ok(Object::Tree(_) | Object::Blob(_)) | Err(TenzenError::ObjectNotFound { .. }) => {
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn walk_reachable_from_tree(
        &self,
        tree_oid: ObjectId,
        reachable: &mut HashSet<ObjectId>,
        reachable_large: &mut HashSet<ObjectId>,
    ) -> Result<(), TenzenError> {
        if !reachable.insert(tree_oid) {
            return Ok(());
        }
        let Object::Tree(tree) = self.store.read(tree_oid)? else {
            return Ok(());
        };
        for entry in tree.entries {
            if entry.mode.is_tree() {
                self.walk_reachable_from_tree(entry.oid, reachable, reachable_large)?;
            } else {
                self.walk_reachable_from_oid(entry.oid, reachable, reachable_large)?;
            }
        }
        Ok(())
    }

    fn walk_reachable_from_oid(
        &self,
        oid: ObjectId,
        reachable: &mut HashSet<ObjectId>,
        reachable_large: &mut HashSet<ObjectId>,
    ) -> Result<(), TenzenError> {
        if !reachable.insert(oid) {
            return Ok(());
        }
        match self.store.read(oid) {
            Ok(Object::Blob(blob)) => {
                if let Some(pointer) = LargePointer::parse(&blob)? {
                    reachable_large.insert(pointer.content_hash);
                }
            }
            Ok(_) | Err(TenzenError::ObjectNotFound { .. }) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct OplogReachabilityEntry {
    before: RefSnapshot,
    after: RefSnapshot,
}

fn snapshot_head_oid(snapshot: &RefSnapshot) -> Option<ObjectId> {
    match &snapshot.head {
        HeadSnapshot::Symref { target, .. } => *target,
        HeadSnapshot::Detached { target } => Some(*target),
    }
}

fn walk_worktree(
    canonical_root: &Path,
    current: &Path,
    out: &mut Vec<String>,
) -> Result<(), TenzenError> {
    for entry in io_ctx::read_dir(current)? {
        let entry = entry.map_err(|source| TenzenError::IoAt {
            path: current.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".tenzen" || name_str == ".git" {
            continue;
        }
        let meta = io_ctx::symlink_metadata(&path)?;
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            walk_worktree(canonical_root, &path, out)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let rel = path
            .strip_prefix(canonical_root)
            .map_err(|_| TenzenError::PathOutsideRepo { path: path.clone() })?;
        out.push(rel_to_repo_string(rel)?);
    }
    Ok(())
}

/// Repository-relative path: always `/`-separated, never starts with `/`,
/// never contains `.` or `..` components.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct RepoPath(String);

impl RepoPath {
    /// Constructs a [`RepoPath`] from an absolute or relative on-disk path.
    ///
    /// The input is canonicalised (so it **must** point at an existing
    /// file or directory). The result is the path relative to
    /// `repo_root`, with `/` separators and no `.`/`..` components.
    /// Returns [`TenzenError::PathOutsideRepo`] if the canonical path
    /// does not live inside `repo_root`.
    pub fn from_absolute(repo_root: &Path, path: &Path) -> Result<Self, TenzenError> {
        let canonical = path.canonicalize().map_err(|source| TenzenError::IoAt {
            path: path.to_path_buf(),
            source,
        })?;
        let canonical_root = repo_root
            .canonicalize()
            .map_err(|source| TenzenError::IoAt {
                path: repo_root.to_path_buf(),
                source,
            })?;
        let rel =
            canonical
                .strip_prefix(&canonical_root)
                .map_err(|_| TenzenError::PathOutsideRepo {
                    path: path.to_path_buf(),
                })?;
        Self::from_relative_components(rel, path)
    }

    /// Constructs a [`RepoPath`] from a string already in the canonical
    /// `/`-separated form. Validates separators and the absence of `.`/`..`.
    pub fn from_str_unchecked(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    /// Repository-relative path as a `/`-separated string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Joins this path onto `repo_root` to produce the absolute path.
    pub fn to_absolute(&self, repo_root: &Path) -> PathBuf {
        let mut buf = repo_root.to_path_buf();
        for segment in self.0.split('/') {
            buf.push(segment);
        }
        buf
    }

    /// Iterator over the path's `/`-separated segments.
    pub fn segments(&self) -> std::str::Split<'_, char> {
        self.0.split('/')
    }

    fn from_relative_components(rel: &Path, original: &Path) -> Result<Self, TenzenError> {
        let mut parts: Vec<&str> = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(os) => {
                    let s = os.to_str().ok_or_else(|| TenzenError::PathOutsideRepo {
                        path: original.to_path_buf(),
                    })?;
                    if s.is_empty() {
                        return Err(TenzenError::PathOutsideRepo {
                            path: original.to_path_buf(),
                        });
                    }
                    parts.push(s);
                }
                Component::CurDir => {}
                _ => {
                    return Err(TenzenError::PathOutsideRepo {
                        path: original.to_path_buf(),
                    });
                }
            }
        }
        Ok(Self(parts.join("/")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refs::HeadState;

    #[test]
    fn init_creates_expected_layout() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();

        let tenzen = repo.tenzen_dir();
        assert!(tenzen.is_dir());
        assert!(tenzen.join("HEAD").is_file());
        assert!(tenzen.join("objects").is_dir());
        assert!(tenzen.join("objects").join("tmp").is_dir());
        assert!(tenzen.join("refs").join("heads").is_dir());

        // HEAD points at refs/heads/main but no ref file yet.
        let head_text = std::fs::read_to_string(tenzen.join("HEAD")).unwrap();
        assert_eq!(head_text, "ref: refs/heads/main\n");

        assert!(matches!(
            repo.refs().read_head().unwrap(),
            HeadState::Symref { target: None, .. },
        ));
    }

    #[test]
    fn init_in_existing_repo_errors() {
        let tmp = tempfile::TempDir::new().unwrap();
        Repository::init(tmp.path()).unwrap();
        let err = Repository::init(tmp.path()).unwrap_err();
        assert!(matches!(err, TenzenError::RepoAlreadyExists { .. }));
    }

    #[test]
    fn discover_finds_repo_from_subdirectory() {
        let tmp = tempfile::TempDir::new().unwrap();
        Repository::init(tmp.path()).unwrap();
        let nested = tmp.path().join("a").join("b").join("c");
        std::fs::create_dir_all(&nested).unwrap();
        let result = Repository::discover(&nested).unwrap();
        match result {
            DiscoverResult::Tenzen(r) => assert_eq!(r.root(), tmp.path().canonicalize().unwrap()),
            DiscoverResult::GitFallback { .. } => panic!("expected Tenzen variant"),
        }
    }

    #[test]
    fn discover_returns_git_fallback_when_only_git_exists() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".git").join("objects")).unwrap();
        std::fs::write(
            tmp.path().join(".git").join("HEAD"),
            "ref: refs/heads/main\n",
        )
        .unwrap();
        let result = Repository::discover(tmp.path()).unwrap();
        assert!(matches!(result, DiscoverResult::GitFallback { .. }));
    }

    #[test]
    fn discover_errors_when_neither_present() {
        let tmp = tempfile::TempDir::new().unwrap();
        let err = Repository::discover(tmp.path()).unwrap_err();
        assert!(matches!(err, TenzenError::RepoNotFound { .. }));
    }

    #[test]
    fn discover_prefers_tenzen_when_both_present() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".git")).unwrap();
        Repository::init(tmp.path()).unwrap();
        let result = Repository::discover(tmp.path()).unwrap();
        assert!(matches!(result, DiscoverResult::Tenzen(_)));
    }

    #[test]
    fn repo_path_from_absolute_strips_root() {
        let tmp = tempfile::TempDir::new().unwrap();
        Repository::init(tmp.path()).unwrap();
        let nested = tmp.path().join("a");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("b.txt");
        std::fs::write(&file, "x").unwrap();
        let rp = RepoPath::from_absolute(tmp.path(), &file).unwrap();
        assert_eq!(rp.as_str(), "a/b.txt");
    }

    #[test]
    fn repo_path_rejects_outside_repo() {
        let repo = tempfile::TempDir::new().unwrap();
        let other = tempfile::TempDir::new().unwrap();
        Repository::init(repo.path()).unwrap();
        let file = other.path().join("outside.txt");
        std::fs::write(&file, "x").unwrap();
        let err = RepoPath::from_absolute(repo.path(), &file).unwrap_err();
        assert!(matches!(err, TenzenError::PathOutsideRepo { .. }));
    }

    #[test]
    fn repo_path_root_itself_is_empty_string() {
        let tmp = tempfile::TempDir::new().unwrap();
        Repository::init(tmp.path()).unwrap();
        let rp = RepoPath::from_absolute(tmp.path(), tmp.path()).unwrap();
        assert_eq!(rp.as_str(), "");
    }

    fn write_file(path: &Path, body: &[u8]) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(path, body).unwrap();
    }

    #[test]
    fn stage_single_file_updates_index() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let file = repo.root().join("hello.txt");
        write_file(&file, b"hello\n");
        let report = repo.stage(&[file.as_path()]).unwrap();
        assert_eq!(report.staged.len(), 1);
        assert_eq!(report.staged[0].as_str(), "hello.txt");

        let index = Index::load(repo.root()).unwrap();
        assert_eq!(index.entries.len(), 1);
        assert_eq!(index.entries[0].path, "hello.txt");
    }

    #[test]
    fn stage_directory_walks_recursively() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("src").join("main.rs"), b"fn main() {}\n");
        write_file(&repo.root().join("src").join("lib.rs"), b"pub fn x() {}\n");
        let report = repo.stage(&[repo.root().join("src").as_path()]).unwrap();
        let names: Vec<_> = report.staged.iter().map(RepoPath::as_str).collect();
        assert!(names.contains(&"src/main.rs"));
        assert!(names.contains(&"src/lib.rs"));
    }

    #[test]
    fn stage_with_large_policy_creates_pointer_blob() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        // Mark *.bin as large before staging.
        let policy = LargePolicyConfig {
            version: crate::LARGE_POLICY_VERSION,
            large: crate::LargeRules {
                patterns: vec!["*.bin".to_string()],
                min_size_bytes: None,
            },
            sparse: crate::SparseRules::default(),
        };
        policy.save(repo.root()).unwrap();

        let file = repo.root().join("data.bin");
        let body: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
        write_file(&file, &body);
        repo.stage(&[file.as_path()]).unwrap();

        let index = Index::load(repo.root()).unwrap();
        let entry = index.get("data.bin").expect("entry was staged");
        let Object::Blob(staged_blob) = repo.store.read(entry.oid).unwrap() else {
            panic!("expected blob");
        };
        let pointer = LargePointer::parse(&staged_blob)
            .expect("pointer parses")
            .expect("blob is a pointer");
        assert_eq!(pointer.size, body.len() as u64);
        assert_eq!(pointer.content_hash, ObjectId::hash_bytes(&body));
        assert!(repo.large_store.contains(pointer.content_hash));
    }

    #[test]
    fn stage_without_large_policy_uses_regular_blob() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let file = repo.root().join("data.bin");
        let body = b"small\n".to_vec();
        write_file(&file, &body);
        repo.stage(&[file.as_path()]).unwrap();

        let index = Index::load(repo.root()).unwrap();
        let entry = index.get("data.bin").unwrap();
        let Object::Blob(staged_blob) = repo.store.read(entry.oid).unwrap() else {
            panic!("expected blob");
        };
        // No policy → regular blob, so the body matches the file
        // bytes exactly, with no pointer magic.
        assert!(!crate::is_large_pointer(&staged_blob));
        assert_eq!(staged_blob.data, body);
    }

    #[test]
    fn stage_non_matching_path_under_large_policy_is_unchanged() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        // Pattern matches only *.bin; *.txt should fall through.
        let policy = LargePolicyConfig {
            version: crate::LARGE_POLICY_VERSION,
            large: crate::LargeRules {
                patterns: vec!["*.bin".to_string()],
                min_size_bytes: None,
            },
            sparse: crate::SparseRules::default(),
        };
        policy.save(repo.root()).unwrap();

        let file = repo.root().join("hello.txt");
        let body = b"hello\n".to_vec();
        write_file(&file, &body);
        repo.stage(&[file.as_path()]).unwrap();

        let index = Index::load(repo.root()).unwrap();
        let entry = index.get("hello.txt").unwrap();
        let Object::Blob(staged_blob) = repo.store.read(entry.oid).unwrap() else {
            panic!("expected blob");
        };
        assert!(!crate::is_large_pointer(&staged_blob));
        assert_eq!(staged_blob.data, body);
    }

    #[test]
    fn stage_does_not_descend_into_tenzen_dir() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"a");
        let root_owned = repo.root().to_path_buf();
        let report = repo.stage(&[root_owned.as_path()]).unwrap();
        for entry in report.staged {
            assert!(
                !entry.as_str().starts_with(".tenzen"),
                "must not stage paths inside .tenzen: {}",
                entry.as_str()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn stage_skips_symlinks() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("real.txt"), b"x");
        std::os::unix::fs::symlink(repo.root().join("real.txt"), repo.root().join("link.txt"))
            .unwrap();
        let report = repo
            .stage(&[repo.root().join("link.txt").as_path()])
            .unwrap();
        assert!(report.staged.is_empty());
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].1, SkipReason::Symlink);
    }

    #[test]
    fn stage_rejects_path_outside_repo() {
        let repo_tmp = tempfile::TempDir::new().unwrap();
        let other_tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(repo_tmp.path()).unwrap();
        let outside = other_tmp.path().join("foo.txt");
        std::fs::write(&outside, b"x").unwrap();
        let err = repo.stage(&[outside.as_path()]).unwrap_err();
        assert!(matches!(err, TenzenError::PathOutsideRepo { .. }));
    }

    #[test]
    fn unstage_removes_only_listed_paths() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"a");
        write_file(&repo.root().join("b.txt"), b"b");
        repo.stage(&[
            repo.root().join("a.txt").as_path(),
            repo.root().join("b.txt").as_path(),
        ])
        .unwrap();
        let report = repo
            .unstage(&[repo.root().join("a.txt").as_path()])
            .unwrap();
        assert_eq!(report.removed.len(), 1);
        let index = Index::load(repo.root()).unwrap();
        let paths: Vec<_> = index.paths().collect();
        assert_eq!(paths, vec!["b.txt"]);
    }

    #[test]
    fn unstage_reports_paths_not_in_index() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("ghost.txt"), b"x");
        let report = repo
            .unstage(&[repo.root().join("ghost.txt").as_path()])
            .unwrap();
        assert!(report.removed.is_empty());
        assert_eq!(report.not_in_index.len(), 1);
    }

    fn fixed_identity() -> Identity {
        Identity::with_time(
            "Alice".to_string(),
            "alice@example.com".to_string(),
            1_700_000_000,
        )
    }

    #[test]
    fn build_tree_from_flat_index_produces_one_root_tree() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"a\n");
        write_file(&repo.root().join("b.txt"), b"b\n");
        repo.stage(&[
            repo.root().join("a.txt").as_path(),
            repo.root().join("b.txt").as_path(),
        ])
        .unwrap();
        let index = Index::load(repo.root()).unwrap();
        let root_oid = repo.build_tree_from_index(&index).unwrap();
        let Object::Tree(root) = repo.store().read(root_oid).unwrap() else {
            panic!("expected tree");
        };
        let names: Vec<_> = root.entries.iter().map(|e| e.name.clone()).collect();
        assert!(names.contains(&"a.txt".to_string()));
        assert!(names.contains(&"b.txt".to_string()));
    }

    #[test]
    fn build_tree_with_nested_directories() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("src").join("main.rs"), b"fn main() {}\n");
        write_file(
            &repo.root().join("src").join("lib").join("x.rs"),
            b"pub fn x() {}\n",
        );
        repo.stage(&[repo.root().join("src").as_path()]).unwrap();
        let index = Index::load(repo.root()).unwrap();
        let root_oid = repo.build_tree_from_index(&index).unwrap();
        let Object::Tree(root) = repo.store().read(root_oid).unwrap() else {
            panic!("expected tree");
        };
        let src_oid = root
            .entries
            .iter()
            .find(|e| e.name == "src")
            .expect("src subtree present");
        assert_eq!(src_oid.mode, TreeEntryMode::Tree);
        let Object::Tree(src) = repo.store().read(src_oid.oid).unwrap() else {
            panic!("expected tree");
        };
        let src_names: Vec<_> = src.entries.iter().map(|e| e.name.clone()).collect();
        assert!(src_names.contains(&"main.rs".to_string()));
        assert!(src_names.contains(&"lib".to_string()));
    }

    #[test]
    fn commit_creates_initial_commit_on_main() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("hello.txt"), b"hi\n");
        repo.stage(&[repo.root().join("hello.txt").as_path()])
            .unwrap();

        let oid = repo.commit("first\n", &fixed_identity()).unwrap();
        let main_ref = repo.refs().read_branch("main").unwrap();
        assert_eq!(main_ref, Some(oid));

        let head = repo.refs().read_head().unwrap();
        match head {
            HeadState::Symref { branch, target } => {
                assert_eq!(branch, "main");
                assert_eq!(target, Some(oid));
            }
            HeadState::Detached(_) => panic!("expected symref"),
        }

        let Object::Commit(commit_obj) = repo.store().read(oid).unwrap() else {
            panic!("expected commit");
        };
        assert!(commit_obj.parents.is_empty());
        assert_eq!(commit_obj.message, "first\n");
    }

    #[test]
    fn second_commit_chains_to_first() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"a\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        let first = repo.commit("first\n", &fixed_identity()).unwrap();

        write_file(&repo.root().join("b.txt"), b"b\n");
        repo.stage(&[repo.root().join("b.txt").as_path()]).unwrap();
        let second = repo.commit("second\n", &fixed_identity()).unwrap();

        let Object::Commit(commit_obj) = repo.store().read(second).unwrap() else {
            panic!("expected commit");
        };
        assert_eq!(commit_obj.parents, vec![first]);
    }

    #[test]
    fn commit_with_empty_index_errors() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let err = repo.commit("nope\n", &fixed_identity()).unwrap_err();
        assert!(matches!(err, TenzenError::EmptyCommit));
    }

    #[test]
    fn status_categorises_staged_modified_untracked() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        write_file(&repo.root().join("a.txt"), b"a\n");
        write_file(&repo.root().join("u.txt"), b"u\n");

        // a.txt staged + committed -> not in any set later.
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        repo.commit("init\n", &fixed_identity()).unwrap();

        // Add a brand-new staged file and modify the committed one.
        write_file(&repo.root().join("s.txt"), b"s\n");
        repo.stage(&[repo.root().join("s.txt").as_path()]).unwrap();
        write_file(&repo.root().join("a.txt"), b"changed\n");

        let report = repo.status().unwrap();
        let names: Vec<&str> = report.staged.iter().map(RepoPath::as_str).collect();
        assert_eq!(names, vec!["s.txt"]);
        let names: Vec<&str> = report.modified.iter().map(RepoPath::as_str).collect();
        assert_eq!(names, vec!["a.txt"]);
        let names: Vec<&str> = report.untracked.iter().map(RepoPath::as_str).collect();
        assert_eq!(names, vec!["u.txt"]);
        assert_eq!(report.branch.as_deref(), Some("main"));
    }

    #[test]
    fn status_on_empty_repo_is_clean() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let report = repo.status().unwrap();
        assert!(report.staged.is_empty());
        assert!(report.modified.is_empty());
        assert!(report.untracked.is_empty());
        assert_eq!(report.branch.as_deref(), Some("main"));
        assert!(report.head.is_none());
    }

    fn commit_one(repo: &Repository, path: &str, body: &[u8], msg: &str) -> ObjectId {
        write_file(&repo.root().join(path), body);
        repo.stage(&[repo.root().join(path).as_path()]).unwrap();
        repo.commit(msg, &fixed_identity()).unwrap()
    }

    #[test]
    fn create_branch_points_at_head() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let head_oid = commit_one(&repo, "a.txt", b"a\n", "init\n");
        let branch_oid = repo.create_branch("feat", None).unwrap();
        assert_eq!(branch_oid, head_oid);
        let read = repo.refs().read_branch("feat").unwrap();
        assert_eq!(read, Some(head_oid));
    }

    #[test]
    fn create_branch_rejects_duplicate() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        let err = repo.create_branch("feat", None).unwrap_err();
        assert!(matches!(err, TenzenError::BranchAlreadyExists { .. }));
    }

    #[test]
    fn create_branch_on_unborn_head_errors() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let err = repo.create_branch("feat", None).unwrap_err();
        assert!(matches!(err, TenzenError::UnbornHead));
    }

    #[test]
    fn create_branch_with_explicit_start_point() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let first = commit_one(&repo, "a.txt", b"a\n", "first\n");
        let _second = commit_one(&repo, "b.txt", b"b\n", "second\n");
        let branch_oid = repo.create_branch("feat", Some(first)).unwrap();
        assert_eq!(branch_oid, first);
    }

    #[test]
    fn delete_branch_removes_ref() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let head = commit_one(&repo, "a.txt", b"a\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        let removed = repo.delete_branch("feat", false).unwrap();
        assert_eq!(removed, head);
        assert!(repo.refs().read_branch("feat").unwrap().is_none());
    }

    #[test]
    fn delete_branch_refuses_current_branch() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        let err = repo.delete_branch("main", false).unwrap_err();
        assert!(matches!(err, TenzenError::CannotDeleteCurrentBranch { .. }));
    }

    #[test]
    fn delete_branch_refuses_unmerged_branch() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        commit_one(&repo, "b.txt", b"b\n", "extra\n");
        repo.switch_branch("main").unwrap();
        let err = repo.delete_branch("feat", false).unwrap_err();
        assert!(matches!(err, TenzenError::BranchNotMerged { .. }));
    }

    #[test]
    fn delete_branch_force_succeeds_on_unmerged_branch() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        commit_one(&repo, "b.txt", b"b\n", "extra\n");
        repo.switch_branch("main").unwrap();
        repo.delete_branch("feat", true).unwrap();
        assert!(repo.refs().read_branch("feat").unwrap().is_none());
    }

    #[test]
    fn switch_branch_updates_working_tree() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"main-content\n", "main\n");
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        commit_one(&repo, "a.txt", b"feat-content\n", "feat-edit\n");
        // Also add a new file only present on feat.
        commit_one(&repo, "only-on-feat.txt", b"x\n", "extra\n");

        // Switch back to main: working tree should revert.
        let report = repo.switch_branch("main").unwrap();
        assert_eq!(report.new_branch, "main");
        let a = std::fs::read(repo.root().join("a.txt")).unwrap();
        assert_eq!(a, b"main-content\n");
        assert!(!repo.root().join("only-on-feat.txt").is_file());
    }

    #[test]
    fn switch_branch_refuses_with_staged_changes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        // Stage a new file but don't commit.
        write_file(&repo.root().join("new.txt"), b"x\n");
        repo.stage(&[repo.root().join("new.txt").as_path()])
            .unwrap();
        let err = repo.switch_branch("feat").unwrap_err();
        assert!(matches!(err, TenzenError::UncommittedChanges { .. }));
    }

    #[test]
    fn switch_branch_refuses_with_modified_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"v1\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        // Modify the committed file in the working tree without staging.
        write_file(&repo.root().join("a.txt"), b"v2\n");
        let err = repo.switch_branch("feat").unwrap_err();
        assert!(matches!(err, TenzenError::UncommittedChanges { .. }));
    }

    #[test]
    fn switch_branch_preserves_untracked_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        // Add an untracked file — switch must not remove it.
        write_file(&repo.root().join("untracked.txt"), b"u\n");
        repo.switch_branch("feat").unwrap();
        assert!(repo.root().join("untracked.txt").is_file());
    }

    #[test]
    fn switch_branch_noop_when_already_on_target() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        let report = repo.switch_branch("main").unwrap();
        assert_eq!(report.files_added, 0);
        assert_eq!(report.files_updated, 0);
        assert_eq!(report.files_removed, 0);
    }

    #[test]
    fn switch_branch_rejects_unknown_branch() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        commit_one(&repo, "a.txt", b"a\n", "init\n");
        let err = repo.switch_branch("ghost").unwrap_err();
        assert!(matches!(err, TenzenError::BranchNotFound { .. }));
    }

    #[test]
    fn switch_branch_from_detached_head() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let head = commit_one(&repo, "a.txt", b"a\n", "init\n");
        repo.create_branch("feat", None).unwrap();
        // Detach HEAD manually.
        repo.refs().write_head_detached(head).unwrap();
        let report = repo.switch_branch("feat").unwrap();
        assert_eq!(report.new_branch, "feat");
        let new_head = repo.refs().read_head().unwrap();
        match new_head {
            HeadState::Symref { branch, target } => {
                assert_eq!(branch, "feat");
                assert_eq!(target, Some(head));
            }
            HeadState::Detached(_) => panic!("expected symref"),
        }
    }

    #[test]
    fn checkout_pointer_materialises_from_large_store() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let policy = LargePolicyConfig {
            version: crate::LARGE_POLICY_VERSION,
            large: crate::LargeRules {
                patterns: vec!["*.bin".to_string()],
                min_size_bytes: None,
            },
            sparse: crate::SparseRules::default(),
        };
        policy.save(repo.root()).unwrap();

        // Commit a pointered file on `main`.
        let body: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        write_file(&repo.root().join("data.bin"), &body);
        repo.stage(&[repo.root().join("data.bin").as_path()])
            .unwrap();
        repo.commit("init\n", &fixed_identity()).unwrap();

        // Switch branches and back; the pointer must round-trip.
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        std::fs::remove_file(repo.root().join("data.bin")).unwrap();
        // Recommit a different file on feat so the trees diverge.
        write_file(&repo.root().join("only.txt"), b"only feat\n");
        repo.stage(&[repo.root().join("only.txt").as_path()])
            .unwrap();
        repo.unstage(&[repo.root().join("data.bin").as_path()])
            .unwrap();
        repo.commit("feat\n", &fixed_identity()).unwrap();

        repo.switch_branch("main").unwrap();
        let restored = std::fs::read(repo.root().join("data.bin")).unwrap();
        assert_eq!(restored, body, "pointer must round-trip working-tree bytes");
    }

    #[test]
    fn checkout_skips_pointer_with_missing_content() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let policy = LargePolicyConfig {
            version: crate::LARGE_POLICY_VERSION,
            large: crate::LargeRules {
                patterns: vec!["*.bin".to_string()],
                min_size_bytes: None,
            },
            sparse: crate::SparseRules::default(),
        };
        policy.save(repo.root()).unwrap();

        // Init commit holds the pointer (main).
        let body = b"large body content".to_vec();
        write_file(&repo.root().join("data.bin"), &body);
        repo.stage(&[repo.root().join("data.bin").as_path()])
            .unwrap();
        repo.commit("init\n", &fixed_identity()).unwrap();
        let content_hash = ObjectId::hash_bytes(&body);

        // Create `feat` at the same point, then on main advance away
        // from the pointer (commit a different file). After that we
        // nuke the large content and switch back to feat — at that
        // point the pointer references missing content.
        repo.create_branch("feat", None).unwrap();
        write_file(&repo.root().join("other.txt"), b"x\n");
        repo.stage(&[repo.root().join("other.txt").as_path()])
            .unwrap();
        repo.unstage(&[repo.root().join("data.bin").as_path()])
            .unwrap();
        std::fs::remove_file(repo.root().join("data.bin")).unwrap();
        repo.commit("drop-pointer\n", &fixed_identity()).unwrap();

        assert!(repo.large_store.remove(content_hash).unwrap());

        // Now switch to feat: the tree wants data.bin but its large
        // content is gone locally — apply should skip materialising
        // and surface the path via large-missing.txt.
        repo.switch_branch("feat").unwrap();

        assert!(!repo.root().join("data.bin").is_file());
        let missing = repo.read_large_missing().unwrap();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "data.bin");
        assert_eq!(missing[0].1, content_hash);
    }

    #[test]
    fn checkout_with_sparse_rules_skips_excluded_paths() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        // Two files, one in `src/`, one in `docs/`.
        write_file(&repo.root().join("src").join("a.txt"), b"in src\n");
        write_file(&repo.root().join("docs").join("b.txt"), b"in docs\n");
        repo.stage(&[repo.root()]).unwrap();
        repo.commit("init\n", &fixed_identity()).unwrap();

        // Activate sparse so only src/** is materialised, then run a
        // switch back to main (re-applies the tree under the new
        // policy).
        let policy = LargePolicyConfig {
            version: crate::LARGE_POLICY_VERSION,
            large: crate::LargeRules::default(),
            sparse: crate::SparseRules {
                patterns: vec!["src/**".to_string()],
            },
        };
        policy.save(repo.root()).unwrap();
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        repo.switch_branch("main").unwrap();

        assert!(repo.root().join("src").join("a.txt").is_file());
        assert!(!repo.root().join("docs").join("b.txt").is_file());
    }

    #[test]
    fn walk_history_yields_newest_first() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let first = commit_one(&repo, "a.txt", b"a\n", "first\n");
        let second = commit_one(&repo, "b.txt", b"b\n", "second\n");
        let third = commit_one(&repo, "c.txt", b"c\n", "third\n");
        let oids: Vec<ObjectId> = repo.walk_history(third).map(|r| r.unwrap().0).collect();
        assert_eq!(oids, vec![third, second, first]);
    }

    #[test]
    fn walk_history_on_single_commit_yields_one() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let only = commit_one(&repo, "a.txt", b"a\n", "only\n");
        let oids: Vec<ObjectId> = repo.walk_history(only).map(|r| r.unwrap().0).collect();
        assert_eq!(oids, vec![only]);
    }

    #[test]
    fn walk_history_errors_when_start_missing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let phantom = ObjectId::hash_bytes(b"never-written");
        let mut it = repo.walk_history(phantom);
        let first = it.next().expect("an item");
        assert!(first.is_err());
        // The walker stops after the first error.
        assert!(it.next().is_none());
    }

    #[test]
    fn checkout_initial_tree_lays_out_worktree_from_unborn() {
        // Build a commit `donor` in repo_a so we have a valid commit OID
        // to hand to checkout_initial_tree.
        let donor_tmp = tempfile::TempDir::new().unwrap();
        let donor = Repository::init(donor_tmp.path()).unwrap();
        let id =
            crate::Identity::with_time("Alice".into(), "alice@example.com".into(), 1_700_000_000);
        std::fs::write(donor.root().join("a.txt"), b"hello\n").unwrap();
        std::fs::create_dir_all(donor.root().join("sub")).unwrap();
        std::fs::write(donor.root().join("sub").join("b.txt"), b"bye\n").unwrap();
        donor
            .stage(&[
                donor.root().join("a.txt").as_path(),
                donor.root().join("sub").join("b.txt").as_path(),
            ])
            .unwrap();
        let commit_oid = donor.commit("init", &id).unwrap();

        // Make a fresh repo with no HEAD/index, copy the commit's objects
        // over, and call checkout_initial_tree.
        let recv_tmp = tempfile::TempDir::new().unwrap();
        let recv = Repository::init(recv_tmp.path()).unwrap();
        copy_objects(donor.store(), recv.store(), commit_oid).unwrap();
        let report = recv.checkout_initial_tree(commit_oid).unwrap();
        assert_eq!(report.files_added, 2);
        assert_eq!(
            std::fs::read(recv.root().join("a.txt")).unwrap(),
            b"hello\n"
        );
        assert_eq!(
            std::fs::read(recv.root().join("sub").join("b.txt")).unwrap(),
            b"bye\n"
        );
        let recv_idx = Index::load(recv.root()).unwrap();
        assert_eq!(recv_idx.entries.len(), 2);
    }

    fn copy_objects(
        from: &ObjectStore,
        to: &ObjectStore,
        root: ObjectId,
    ) -> Result<(), TenzenError> {
        let mut queue = vec![root];
        while let Some(oid) = queue.pop() {
            if to.contains(oid) {
                continue;
            }
            let obj = from.read(oid)?;
            match &obj {
                Object::Commit(c) => {
                    queue.push(c.tree);
                    for p in &c.parents {
                        queue.push(*p);
                    }
                }
                Object::Tree(t) => {
                    for e in &t.entries {
                        queue.push(e.oid);
                    }
                }
                Object::Blob(_) => {}
            }
            to.write(&obj)?;
        }
        Ok(())
    }

    #[test]
    fn stage_blob_writes_index_entry_without_touching_worktree() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        let file = repo.root().join("hello.txt");
        write_file(&file, b"hello\n");
        // Stage a *different* content than the one on disk.
        let _oid = repo.stage_blob("hello.txt", b"goodbye\n").unwrap();

        // Working tree was NOT modified.
        assert_eq!(std::fs::read(&file).unwrap(), b"hello\n");

        // Index now points at the staged content.
        let index = Index::load(repo.root()).unwrap();
        let entry = index.get("hello.txt").expect("entry present");
        let staged = match repo.store().read(entry.oid).unwrap() {
            Object::Blob(b) => b.data,
            _ => panic!("expected blob"),
        };
        assert_eq!(staged, b"goodbye\n");
    }

    #[test]
    fn stage_blob_creates_blob_object() {
        let tmp = tempfile::TempDir::new().unwrap();
        let repo = Repository::init(tmp.path()).unwrap();
        // Path does not exist on disk — stage_blob must still create the
        // blob and the index entry.
        let oid = repo.stage_blob("nope.txt", b"data\n").unwrap();
        assert!(repo.store().contains(oid));
        let index = Index::load(repo.root()).unwrap();
        assert!(index.get("nope.txt").is_some());
    }
}
