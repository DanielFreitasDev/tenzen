//! Git ↔ Tenzen object translation.
//!
//! Tenzen's object envelopes are byte-for-byte identical to Git's (same
//! `<kind> SP <size> NUL <body>` shape, same tree-entry layout, same
//! textual commit format) except for two things:
//!
//! 1. **Hash algorithm** — Tenzen uses SHA-256 (32 bytes / 64 hex);
//!    Git uses SHA-1 (20 bytes / 40 hex).
//! 2. **Compression** — Tenzen stores envelopes uncompressed on disk;
//!    Git stores them zlib-deflated.
//!
//! Because the body bytes carry the OIDs of children (in tree entries
//! and commit headers), translating an object is a recursive remap: the
//! body must be re-encoded with the children's Tenzen OIDs *before* it
//! gets hashed. This module persists that mapping under
//! `.tenzen/git-map.json` so subsequent `tz sync` calls reuse the
//! work done by `tz clone`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tenzen_core::{
    Blob, Commit, CommitAuthor, Object, ObjectId, ObjectStore, TenzenError, Tree, TreeEntry,
    TreeEntryMode,
};

/// Persisted name of the SHA-1 → SHA-256 mapping inside `.tenzen/`.
pub const HASH_MAP_FILE: &str = "git-map.json";

/// On-disk shape of `.tenzen/git-map.json`.
///
/// `version = 1` stored only `git_to_tenzen`. `version = 2` introduces
/// `tenzen_to_git` so push can re-encode Tenzen objects back into Git
/// without walking the entire git-to-tenzen map. v1 files load
/// transparently (the reverse map starts empty).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct OnDiskMap {
    version: u32,
    #[serde(default)]
    git_to_tenzen: BTreeMap<String, String>,
    #[serde(default)]
    tenzen_to_git: BTreeMap<String, String>,
}

const MAP_VERSION: u32 = 2;

/// Persistent SHA-1 ↔ SHA-256 translation table. Two indices are kept
/// in lock-step:
///   * `git_to_tenzen` — for `fetch` / `clone` (decode Git → write Tenzen).
///   * `tenzen_to_git` — for `push` (decode Tenzen → write Git).
pub(crate) struct HashMapStore {
    path: PathBuf,
    git_to_tenzen: BTreeMap<gix::ObjectId, ObjectId>,
    tenzen_to_git: BTreeMap<ObjectId, gix::ObjectId>,
}

impl HashMapStore {
    /// Loads (or creates) the map under `<repo_root>/.tenzen/git-map.json`.
    pub fn load(repo_root: &Path) -> Result<Self, TenzenError> {
        let path = repo_root.join(".tenzen").join(HASH_MAP_FILE);
        if !path.exists() {
            return Ok(Self {
                path,
                git_to_tenzen: BTreeMap::new(),
                tenzen_to_git: BTreeMap::new(),
            });
        }
        let bytes = std::fs::read(&path).map_err(|source| TenzenError::IoAt {
            path: path.clone(),
            source,
        })?;
        let on_disk: OnDiskMap =
            serde_json::from_slice(&bytes).map_err(|e| TenzenError::InvalidObject {
                context: "git-map.json".to_string(),
                reason: e.to_string(),
            })?;
        let mut git_to_tenzen = BTreeMap::new();
        for (sha1_hex, sha256_hex) in on_disk.git_to_tenzen {
            let sha1 = gix::ObjectId::from_hex(sha1_hex.as_bytes()).map_err(|e| {
                TenzenError::InvalidObject {
                    context: "git-map.json sha1".to_string(),
                    reason: e.to_string(),
                }
            })?;
            let sha256 = ObjectId::from_hex(&sha256_hex)?;
            git_to_tenzen.insert(sha1, sha256);
        }
        let mut tenzen_to_git = BTreeMap::new();
        for (sha256_hex, sha1_hex) in on_disk.tenzen_to_git {
            let sha256 = ObjectId::from_hex(&sha256_hex)?;
            let sha1 = gix::ObjectId::from_hex(sha1_hex.as_bytes()).map_err(|e| {
                TenzenError::InvalidObject {
                    context: "git-map.json sha1".to_string(),
                    reason: e.to_string(),
                }
            })?;
            tenzen_to_git.insert(sha256, sha1);
        }
        // For v1 files, rebuild the reverse index from the forward one.
        if tenzen_to_git.is_empty() && !git_to_tenzen.is_empty() {
            for (sha1, sha256) in &git_to_tenzen {
                tenzen_to_git.insert(*sha256, *sha1);
            }
        }
        Ok(Self {
            path,
            git_to_tenzen,
            tenzen_to_git,
        })
    }

    /// Writes the table back to disk.
    pub fn save(&self) -> Result<(), TenzenError> {
        let on_disk = OnDiskMap {
            version: MAP_VERSION,
            git_to_tenzen: self
                .git_to_tenzen
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_hex()))
                .collect(),
            tenzen_to_git: self
                .tenzen_to_git
                .iter()
                .map(|(k, v)| (k.to_hex(), v.to_string()))
                .collect(),
        };
        let bytes =
            serde_json::to_vec_pretty(&on_disk).map_err(|e| TenzenError::InvalidObject {
                context: "git-map.json".to_string(),
                reason: e.to_string(),
            })?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| TenzenError::IoAt {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        // Atomic replace: write to <path>.tmp then rename.
        let tmp_path = self.path.with_extension("json.tmp");
        std::fs::write(&tmp_path, bytes).map_err(|source| TenzenError::IoAt {
            path: tmp_path.clone(),
            source,
        })?;
        std::fs::rename(&tmp_path, &self.path).map_err(|source| TenzenError::IoAt {
            path: self.path.clone(),
            source,
        })
    }

    fn get(&self, sha1: gix::ObjectId) -> Option<ObjectId> {
        self.git_to_tenzen.get(&sha1).copied()
    }

    /// Forward lookup — Git SHA-1 → Tenzen SHA-256. Used by `push` to
    /// label the previous tip of a remote ref.
    pub(crate) fn tenzen_oid_for(&self, sha1: gix::ObjectId) -> Option<ObjectId> {
        self.git_to_tenzen.get(&sha1).copied()
    }

    /// Reverse lookup — Tenzen SHA-256 → Git SHA-1. Used by `push`.
    pub(crate) fn git_oid_for(&self, tenzen: ObjectId) -> Option<gix::ObjectId> {
        self.tenzen_to_git.get(&tenzen).copied()
    }

    fn insert(&mut self, sha1: gix::ObjectId, sha256: ObjectId) {
        self.git_to_tenzen.insert(sha1, sha256);
        self.tenzen_to_git.insert(sha256, sha1);
    }

    /// Public alias for the crate-internal insert. Push needs to record
    /// pairs it produced while encoding Tenzen→Git so subsequent runs
    /// reuse the same OIDs.
    pub(crate) fn insert_pair(&mut self, sha1: gix::ObjectId, sha256: ObjectId) {
        self.insert(sha1, sha256);
    }

    /// Number of entries — useful for tests and `tz oplog` summaries.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.git_to_tenzen.len()
    }
}

/// Recursive translator. One instance lives for the duration of a clone
/// or fetch and is dropped together with the gix repository handle.
pub(crate) struct Translator<'a> {
    git: &'a gix::Repository,
    store: &'a ObjectStore,
    map: &'a mut HashMapStore,
    in_progress: HashSet<gix::ObjectId>,
    /// Number of objects this translator wrote (added to the Tenzen store
    /// this session). Already-cached objects do NOT count.
    pub written: usize,
}

impl<'a> Translator<'a> {
    pub fn new(
        git: &'a gix::Repository,
        store: &'a ObjectStore,
        map: &'a mut HashMapStore,
    ) -> Self {
        Self {
            git,
            store,
            map,
            in_progress: HashSet::new(),
            written: 0,
        }
    }

    /// Translates a commit and every ancestor / tree / blob reachable
    /// from it. Returns the Tenzen OID of the commit itself.
    ///
    /// Commit parents are walked **iteratively** via a worklist to avoid
    /// stack-overflowing on long linear histories. Subtree/blob
    /// recursion is bounded by repo depth and uses ordinary call
    /// recursion.
    pub fn translate_commit_reachable(
        &mut self,
        head: gix::ObjectId,
    ) -> Result<ObjectId, TenzenError> {
        // Two-pass walk: (1) collect commits in reverse-topological
        // order (leaves first) so that when we encode a commit, all
        // parents have already been translated. (2) translate them in
        // that order.
        let order = collect_commit_topo_order(self.git, head)?;
        let mut last: Option<ObjectId> = None;
        for sha1 in order {
            let oid = self.translate_commit_body(sha1)?;
            if sha1 == head {
                last = Some(oid);
            }
        }
        last.ok_or_else(|| TenzenError::NetworkError {
            reason: format!("head {head} not reached during translation"),
        })
    }

    fn translate_blob(&mut self, sha1: gix::ObjectId) -> Result<ObjectId, TenzenError> {
        if let Some(cached) = self.map.get(sha1) {
            return Ok(cached);
        }
        let obj = self
            .git
            .find_object(sha1)
            .map_err(|e| TenzenError::NetworkError {
                reason: format!("find blob {sha1}: {e}"),
            })?;
        let blob = obj
            .try_into_blob()
            .map_err(|e| TenzenError::InvalidObject {
                context: "git blob".to_string(),
                reason: format!("{sha1} is not a blob: {e:?}"),
            })?;
        let tenzen_obj = Object::Blob(Blob::new(blob.data.clone()));
        let oid = self.store.write(&tenzen_obj)?;
        self.map.insert(sha1, oid);
        self.written += 1;
        Ok(oid)
    }

    fn translate_tree(
        &mut self,
        sha1: gix::ObjectId,
        path_so_far: &str,
    ) -> Result<ObjectId, TenzenError> {
        if let Some(cached) = self.map.get(sha1) {
            return Ok(cached);
        }
        if !self.in_progress.insert(sha1) {
            return Err(TenzenError::CommitGraphCycle {
                oid: sha1.to_string(),
            });
        }
        let obj = self
            .git
            .find_object(sha1)
            .map_err(|e| TenzenError::NetworkError {
                reason: format!("find tree {sha1}: {e}"),
            })?;
        let tree = obj
            .try_into_tree()
            .map_err(|e| TenzenError::InvalidObject {
                context: "git tree".to_string(),
                reason: format!("{sha1} is not a tree: {e:?}"),
            })?;

        let mut entries: Vec<TreeEntry> = Vec::with_capacity(tree.iter().count());
        for entry_res in tree.iter() {
            let entry = entry_res.map_err(|e| TenzenError::InvalidObject {
                context: "git tree entry".to_string(),
                reason: e.to_string(),
            })?;
            let name = entry.filename().to_string();
            let child_path = if path_so_far.is_empty() {
                name.clone()
            } else {
                format!("{path_so_far}/{name}")
            };
            // gix's `EntryKind`/`EntryMode`: handle Blob / BlobExecutable / Tree.
            // Reject symlinks (Link) and gitlinks (Commit).
            let child_sha1 = entry.oid().to_owned();
            let (mode, child_oid) = match entry.mode().kind() {
                gix::object::tree::EntryKind::Blob => {
                    let oid = self.translate_blob(child_sha1)?;
                    (TreeEntryMode::File, oid)
                }
                gix::object::tree::EntryKind::BlobExecutable => {
                    let oid = self.translate_blob(child_sha1)?;
                    (TreeEntryMode::Executable, oid)
                }
                gix::object::tree::EntryKind::Tree => {
                    let oid = self.translate_tree(child_sha1, &child_path)?;
                    (TreeEntryMode::Tree, oid)
                }
                gix::object::tree::EntryKind::Link => {
                    return Err(TenzenError::UnsupportedGitObjectMode {
                        mode_octal: "120000".to_string(),
                        path: child_path,
                    });
                }
                gix::object::tree::EntryKind::Commit => {
                    return Err(TenzenError::UnsupportedGitObjectMode {
                        mode_octal: "160000".to_string(),
                        path: child_path,
                    });
                }
            };
            entries.push(TreeEntry {
                mode,
                name,
                oid: child_oid,
            });
        }

        let tenzen_tree = Object::Tree(Tree::new(entries));
        let oid = self.store.write(&tenzen_tree)?;
        self.map.insert(sha1, oid);
        self.written += 1;
        self.in_progress.remove(&sha1);
        Ok(oid)
    }

    fn translate_commit_body(&mut self, sha1: gix::ObjectId) -> Result<ObjectId, TenzenError> {
        if let Some(cached) = self.map.get(sha1) {
            return Ok(cached);
        }
        let obj = self
            .git
            .find_object(sha1)
            .map_err(|e| TenzenError::NetworkError {
                reason: format!("find commit {sha1}: {e}"),
            })?;
        let commit = obj
            .try_into_commit()
            .map_err(|e| TenzenError::InvalidObject {
                context: "git commit".to_string(),
                reason: format!("{sha1} is not a commit: {e:?}"),
            })?;
        let decoded = commit.decode().map_err(|e| TenzenError::InvalidObject {
            context: "git commit decode".to_string(),
            reason: e.to_string(),
        })?;

        let tree_sha1 = decoded.tree();
        let tenzen_tree = self.translate_tree(tree_sha1, "")?;

        let mut parents = Vec::new();
        for parent_sha1 in decoded.parents() {
            let parent_oid =
                self.map
                    .get(parent_sha1)
                    .ok_or_else(|| TenzenError::NetworkError {
                        reason: format!(
                            "parent {parent_sha1} not yet translated when encoding {sha1} \
                         — caller must walk in reverse-topological order"
                        ),
                    })?;
            parents.push(parent_oid);
        }

        let author = git_signature_to_author(&decoded.author);
        let committer = git_signature_to_author(&decoded.committer);
        let message_bytes = decoded.message.to_vec();
        let message = String::from_utf8_lossy(&message_bytes).into_owned();

        let tenzen_commit = Commit {
            tree: tenzen_tree,
            parents,
            author,
            committer,
            signature: None,
            change_id: None,
            message,
        };
        let obj = Object::Commit(tenzen_commit);
        let oid = self.store.write(&obj)?;
        self.map.insert(sha1, oid);
        self.written += 1;
        Ok(oid)
    }
}

fn git_signature_to_author(sig: &gix::actor::SignatureRef<'_>) -> CommitAuthor {
    let name = sig.name.to_string();
    let email = sig.email.to_string();
    let unix_seconds = sig.time.seconds;
    let tz_offset_minutes = sig.time.offset / 60;
    CommitAuthor {
        name,
        email,
        unix_seconds,
        tz_offset_minutes,
    }
}

/// Returns commits reachable from `head` in reverse-topological order
/// (parents before children). Uses an iterative DFS to avoid recursion
/// blowing the stack on long histories.
fn collect_commit_topo_order(
    repo: &gix::Repository,
    head: gix::ObjectId,
) -> Result<Vec<gix::ObjectId>, TenzenError> {
    let mut order = Vec::new();
    let mut visited: HashSet<gix::ObjectId> = HashSet::new();
    // Stack entry: (commit, did_we_visit_parents_yet)
    let mut stack: Vec<(gix::ObjectId, bool)> = vec![(head, false)];
    while let Some((oid, expanded)) = stack.pop() {
        if expanded {
            // Second visit: all parents are already on `order`. Append us.
            if visited.insert(oid) {
                order.push(oid);
            }
            continue;
        }
        if visited.contains(&oid) {
            continue;
        }
        // Re-push as expanded; then push parents to be processed first.
        stack.push((oid, true));
        let obj = repo
            .find_object(oid)
            .map_err(|e| TenzenError::NetworkError {
                reason: format!("find commit {oid}: {e}"),
            })?;
        let commit = obj
            .try_into_commit()
            .map_err(|e| TenzenError::InvalidObject {
                context: "git commit".to_string(),
                reason: format!("{oid} is not a commit: {e:?}"),
            })?;
        let decoded = commit.decode().map_err(|e| TenzenError::InvalidObject {
            context: "git commit decode".to_string(),
            reason: e.to_string(),
        })?;
        for parent in decoded.parents() {
            if !visited.contains(&parent) {
                stack.push((parent, false));
            }
        }
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gix::objs::Commit;
    use smallvec::SmallVec;

    fn write_git_repo_with_one_commit(path: &Path) -> (gix::Repository, gix::ObjectId) {
        let repo = gix::init(path).unwrap();
        // Write a blob, a tree containing it, and a commit.
        let blob_id = repo.write_blob(b"hello\n".as_slice()).unwrap().detach();
        let tree = {
            use gix::objs::tree::{Entry, EntryKind};
            let mut entries = gix::objs::Tree::default();
            entries.entries.push(Entry {
                mode: EntryKind::Blob.into(),
                filename: b"a.txt".as_slice().into(),
                oid: blob_id,
            });
            repo.write_object(&entries).unwrap().detach()
        };
        let commit = {
            let sig = gix::actor::Signature {
                name: "Alice".into(),
                email: "alice@example.com".into(),
                time: gix::date::Time {
                    seconds: 1_700_000_000,
                    offset: 0,
                    sign: gix::date::time::Sign::Plus,
                },
            };
            let c = Commit {
                tree,
                parents: SmallVec::new(),
                author: sig.clone(),
                committer: sig,
                encoding: None,
                message: b"init".as_slice().into(),
                extra_headers: vec![],
            };
            repo.write_object(&c).unwrap().detach()
        };
        (repo, commit)
    }

    #[test]
    fn hash_map_round_trip() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".tenzen")).unwrap();
        let mut map = HashMapStore::load(tmp.path()).unwrap();
        let sha1 = gix::ObjectId::from_hex(b"0123456789abcdef0123456789abcdef01234567").unwrap();
        let sha256 = ObjectId::hash_bytes(b"x");
        map.insert(sha1, sha256);
        map.save().unwrap();
        let reloaded = HashMapStore::load(tmp.path()).unwrap();
        assert_eq!(reloaded.get(sha1), Some(sha256));
    }

    #[test]
    fn translates_single_commit() {
        let src_tmp = tempfile::TempDir::new().unwrap();
        let (gix_repo, head_sha1) = write_git_repo_with_one_commit(src_tmp.path());

        let dst_tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(dst_tmp.path().join(".tenzen").join("objects").join("tmp"))
            .unwrap();
        let store = ObjectStore::open(dst_tmp.path());
        let mut map = HashMapStore::load(dst_tmp.path()).unwrap();
        let mut tx = Translator::new(&gix_repo, &store, &mut map);
        let tenzen_head = tx.translate_commit_reachable(head_sha1).unwrap();
        // 1 commit + 1 tree + 1 blob.
        assert_eq!(tx.written, 3);
        // The cache holds 3 entries too.
        assert_eq!(map.len(), 3);
        // The Tenzen commit decodes back to a `Commit` with our message.
        let obj = store.read(tenzen_head).unwrap();
        match obj {
            Object::Commit(c) => assert!(c.message.contains("init")),
            other => panic!("expected commit, got {:?}", other.kind()),
        }
    }

    #[test]
    fn translation_is_memoised_across_runs() {
        let src_tmp = tempfile::TempDir::new().unwrap();
        let (gix_repo, head_sha1) = write_git_repo_with_one_commit(src_tmp.path());
        let dst_tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(dst_tmp.path().join(".tenzen").join("objects").join("tmp"))
            .unwrap();
        let store = ObjectStore::open(dst_tmp.path());
        let mut map = HashMapStore::load(dst_tmp.path()).unwrap();
        {
            let mut tx = Translator::new(&gix_repo, &store, &mut map);
            tx.translate_commit_reachable(head_sha1).unwrap();
            assert_eq!(tx.written, 3);
        }
        // Second pass: cache hit on every object — nothing new is written.
        let mut tx = Translator::new(&gix_repo, &store, &mut map);
        tx.translate_commit_reachable(head_sha1).unwrap();
        assert_eq!(tx.written, 0);
    }
}
