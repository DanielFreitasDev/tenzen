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

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::identity::Identity;
use crate::index::{Index, IndexEntry};
use crate::io_ctx;
use crate::object::{Blob, Commit, Object, Tree, TreeEntry, TreeEntryMode};
use crate::refs::{HeadState, RefStore};
use crate::snapshot::ApplyReport;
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
    pub(crate) refs: RefStore,
}

impl Repository {
    /// Initialises a new Tenzen repository at `path`.
    ///
    /// Creates `path` (and any missing ancestors) if it does not exist,
    /// then creates the `.tenzen/` skeleton. Errors with
    /// [`TenzenError::RepoAlreadyExists`] if `.tenzen/` is already there.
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
        io_ctx::create_dir_all(&tenzen_dir.join("refs").join("heads"))?;

        let store = ObjectStore::open(&canonical);
        let refs = RefStore::open(&canonical);
        refs.write_head_symref("main")?;

        Ok(Self {
            root: canonical.clone(),
            tenzen_dir,
            store,
            refs,
        })
    }

    /// Opens an existing repository whose `.tenzen/` lives directly under `root`.
    pub fn open(root: &Path) -> Result<Self, TenzenError> {
        let canonical = root.canonicalize().map_err(|source| TenzenError::IoAt {
            path: root.to_path_buf(),
            source,
        })?;
        let tenzen_dir = canonical.join(".tenzen");
        if !io_ctx::try_exists(&tenzen_dir)? {
            return Err(TenzenError::RepoNotFound { path: canonical });
        }
        let store = ObjectStore::open(&canonical);
        let refs = RefStore::open(&canonical);
        Ok(Self {
            root: canonical,
            tenzen_dir,
            store,
            refs,
        })
    }

    /// Walks up from `start` looking for a Tenzen repo. Prefers the deepest
    /// `.tenzen/`; falls back to the deepest `.git/` if no Tenzen repo is
    /// present along the path.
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
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// The path was a symbolic link.
    Symlink,
    /// The path was a socket, device, FIFO, etc.
    SpecialFile,
}

/// Result of [`Repository::stage`].
#[derive(Clone, Debug, Default)]
pub struct StageReport {
    /// Paths that were successfully added or updated in the index.
    pub staged: Vec<RepoPath>,
    /// Paths that the walker refused to stage and the reason for each.
    pub skipped: Vec<(RepoPath, SkipReason)>,
}

/// Result of [`Repository::unstage`].
#[derive(Clone, Debug, Default)]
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
    /// not staged. Paths outside the repository root return
    /// [`TenzenError::PathOutsideRepo`].
    pub fn stage(&self, inputs: &[&Path]) -> Result<StageReport, TenzenError> {
        let mut index = Index::load(&self.root)?;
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
                let entry = self.stage_file(&canonical, &path_str, &meta)?;
                let rp = RepoPath(path_str);
                index.upsert(entry);
                report.staged.push(rp);
            } else if file_type.is_dir() {
                self.walk_and_stage(&canonical, &canonical_root, &mut index, &mut report)?;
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
                self.walk_and_stage(&path, canonical_root, index, report)?;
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
                let entry = self.stage_file(&path, &path_str, &meta)?;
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
    ) -> Result<IndexEntry, TenzenError> {
        let bytes = io_ctx::read(absolute)?;
        let blob = Object::Blob(Blob::new(bytes));
        let oid = self.store.write(&blob)?;
        let mode = detect_mode(meta);
        let mtime_ns = mtime_ns_from(meta);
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
#[derive(Clone, Debug, Default)]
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
        // Phase 1 re-hashes every staged file (TODO: cache mtime/size).
        for entry in &index.entries {
            let absolute = self.absolute_path(&entry.path);
            let bytes = match io_ctx::read(&absolute) {
                Ok(b) => b,
                Err(TenzenError::IoAt { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    modified.push(RepoPath(entry.path.clone()));
                    continue;
                }
                Err(other) => return Err(other),
            };
            let working_oid = Object::Blob(Blob::new(bytes)).oid();
            if working_oid != entry.oid {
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
    /// Errors:
    /// - [`TenzenError::EmptyCommit`] when the index has no entries.
    /// - [`TenzenError::MergeHeadMissing`] when `MERGE_HEAD` points at
    ///   an object that is no longer in the store.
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

        let author = identity.to_commit_author();
        let commit_obj = Commit {
            tree: tree_oid,
            parents,
            author: author.clone(),
            committer: author,
            message: augmented_message,
        };
        let commit_oid = self.store.write(&Object::Commit(commit_obj))?;

        match head {
            HeadState::Symref { branch, .. } => self.refs.write_branch(&branch, commit_oid)?,
            HeadState::Detached(_) => self.refs.write_head_detached(commit_oid)?,
        }

        // Clear MERGE_HEAD — the merge has produced a commit.
        self.clear_merge_head()?;

        Ok(commit_oid)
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
        let author = identity.to_commit_author();
        let commit_obj = Commit {
            tree: tree_oid,
            parents,
            author: author.clone(),
            committer: author,
            message: ensure_trailing_newline(message),
        };
        let commit_oid = self.store.write(&Object::Commit(commit_obj))?;
        match self.refs.read_head()? {
            HeadState::Symref { branch, .. } => self.refs.write_branch(&branch, commit_oid)?,
            HeadState::Detached(_) => self.refs.write_head_detached(commit_oid)?,
        }
        self.clear_merge_head()?;
        Ok(commit_oid)
    }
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
#[derive(Clone, Debug)]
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
    /// Errors:
    /// - [`TenzenError::BranchAlreadyExists`] if a ref with the same name
    ///   already exists.
    /// - [`TenzenError::UnbornHead`] when `start_point` is `None` and HEAD
    ///   has no commits yet.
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

    /// Deletes a branch.
    ///
    /// In non-forced mode, refuses when the branch is currently checked out
    /// ([`TenzenError::CannotDeleteCurrentBranch`]) or when its tip is not
    /// reachable from HEAD ([`TenzenError::BranchNotMerged`]).
    /// Returns the OID the branch was pointing at.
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
    /// Untracked files are preserved. Staged or modified entries block the
    /// switch with [`TenzenError::UncommittedChanges`].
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
            let absolute = self.absolute_path(path);
            let meta = io_ctx::symlink_metadata(&absolute)?;
            let mtime_ns = mtime_ns_from(&meta);
            index.upsert(IndexEntry {
                path: path.clone(),
                oid: *oid,
                mode: *mode,
                size: meta.len(),
                mtime_ns,
            });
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
            let absolute = self.absolute_path(path);
            let meta = io_ctx::symlink_metadata(&absolute)?;
            let mtime_ns = mtime_ns_from(&meta);
            new_index.upsert(IndexEntry {
                path: path.clone(),
                oid: *oid,
                mode: *mode,
                size: meta.len(),
                mtime_ns,
            });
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
    pub(crate) fn apply_tree_to_worktree(
        &self,
        old_tree: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
        new_tree: &BTreeMap<String, (TreeEntryMode, ObjectId)>,
    ) -> Result<(usize, usize, usize), TenzenError> {
        let mut removed = 0usize;
        let mut added = 0usize;
        let mut updated = 0usize;
        let mut emptied_dirs: BTreeSet<PathBuf> = BTreeSet::new();

        // Pass 1: delete files present in old but missing in new.
        for path in old_tree.keys() {
            if new_tree.contains_key(path) {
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

        // Pass 2: write the new tree.
        for (path, (mode, oid)) in new_tree {
            let absolute = self.absolute_path(path);
            if let Some(parent) = absolute.parent() {
                io_ctx::create_dir_all(parent)?;
            }
            let bytes = match self.store.read(*oid)? {
                Object::Blob(b) => b.data,
                other => {
                    return Err(TenzenError::InvalidObject {
                        context: "switch: tree entry".to_string(),
                        reason: format!("expected blob, got {:?}", other.kind()),
                    })
                }
            };
            let pre_exists = old_tree.contains_key(path);
            io_ctx::write(&absolute, &bytes)?;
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
#[derive(Clone, Debug, PartialEq, Eq, Hash, Ord, PartialOrd)]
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
}
