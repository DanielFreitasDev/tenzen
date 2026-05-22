//! Large-file store — raw content addressed by SHA-256.
//!
//! Phase 6 ships this inside `tenzen-core` so the staging and checkout
//! paths can route to it without a new workspace dep. The spec
//! (`tenzen.md` problem 4) assigns the store to `tenzen-storage`; a
//! follow-up phase will move the module there once the crate-graph
//! direction is reversed.
//!
//! Layout under `<repo>/.tenzen/large-objects/`:
//!
//! * `<first 2 hex chars>/<remaining 62 hex chars>` — one file per
//!   large object, holding the **raw file bytes** (not an envelope).
//! * `tmp/` — scratch directory used by atomic writes.

use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

use crate::error::TenzenError;
use crate::hash::{Hasher, ObjectId};
use crate::io_ctx;
use crate::store::persist_loose_atomic;

/// Buffer size used by [`LargeFileStore::write_streaming`] and
/// [`LargeFileStore::copy_to`].
///
/// 64 KiB matches typical streaming I/O sweet spots without forcing a
/// big allocation; large enough to amortise hasher overhead and small
/// enough to keep multi-gigabyte transfers responsive.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// Handle to the `.tenzen/large-objects/` directory.
#[derive(Clone, Debug)]
pub struct LargeFileStore {
    large_dir: PathBuf,
}

impl LargeFileStore {
    /// Opens (does not create) the large-file store at
    /// `<repo_root>/.tenzen/large-objects`.
    pub fn open(repo_root: &Path) -> Self {
        let large_dir = repo_root.join(".tenzen").join("large-objects");
        Self { large_dir }
    }

    /// Returns the absolute path to the store's root directory.
    pub fn large_dir(&self) -> &Path {
        &self.large_dir
    }

    /// Path to the temp/scratch directory used by atomic writes.
    pub fn tmp_dir(&self) -> PathBuf {
        self.large_dir.join("tmp")
    }

    /// Path on disk for a large object with this content hash.
    pub fn loose_path(&self, oid: ObjectId) -> PathBuf {
        let hex = oid.to_hex();
        self.large_dir.join(&hex[..2]).join(&hex[2..])
    }

    /// Returns `true` iff the content with this hash is present in the
    /// store.
    pub fn contains(&self, oid: ObjectId) -> bool {
        self.loose_path(oid).is_file()
    }

    /// Streams `reader` into a fresh temp file, hashing each chunk as it
    /// goes, and atomically renames the result into the store.
    ///
    /// Returns the content hash and the total byte count. Idempotent:
    /// when a previous write of the same content has already landed,
    /// the temp file is discarded silently and the existing OID is
    /// returned. The reader is consumed to EOF either way.
    pub fn write_streaming<R: Read>(&self, mut reader: R) -> Result<(ObjectId, u64), TenzenError> {
        io_ctx::create_dir_all(&self.tmp_dir())?;

        let mut tmp =
            NamedTempFile::new_in(self.tmp_dir()).map_err(|source| TenzenError::IoAt {
                path: self.tmp_dir(),
                source,
            })?;
        let tmp_path = tmp.path().to_path_buf();
        let mut hasher = Hasher::new();
        let mut total: u64 = 0;
        let mut buf = vec![0u8; STREAM_CHUNK_BYTES];

        // Bracket the BufWriter so it gets flushed before we move `tmp`
        // out for the atomic persist.
        {
            let writer = tmp.as_file_mut();
            let mut bw = BufWriter::new(writer);
            loop {
                let n = reader.read(&mut buf).map_err(|source| TenzenError::IoAt {
                    path: tmp_path.clone(),
                    source,
                })?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                total = total.saturating_add(n as u64);
                bw.write_all(&buf[..n])
                    .map_err(|source| TenzenError::IoAt {
                        path: tmp_path.clone(),
                        source,
                    })?;
            }
            bw.flush().map_err(|source| TenzenError::IoAt {
                path: tmp_path.clone(),
                source,
            })?;
        }

        let oid = hasher.finalize();
        let loose = self.loose_path(oid);

        if loose.is_file() {
            // Already present — drop the temp file silently.
            return Ok((oid, total));
        }

        if let Some(parent) = loose.parent() {
            io_ctx::create_dir_all(parent)?;
        }
        persist_loose_atomic(tmp, &loose)?;
        Ok((oid, total))
    }

    /// Opens the large content with this OID for streaming read.
    pub fn read(&self, oid: ObjectId) -> Result<File, TenzenError> {
        let loose = self.loose_path(oid);
        File::open(&loose).map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                TenzenError::ObjectNotFound { oid: oid.to_hex() }
            } else {
                TenzenError::IoAt {
                    path: loose,
                    source,
                }
            }
        })
    }

    /// Streams the large content with this OID into `writer`.
    /// Returns the number of bytes copied.
    pub fn copy_to<W: Write>(&self, oid: ObjectId, writer: &mut W) -> Result<u64, TenzenError> {
        let loose = self.loose_path(oid);
        let mut src = self.read(oid)?;
        let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
        let mut total: u64 = 0;
        loop {
            let n = src.read(&mut buf).map_err(|source| TenzenError::IoAt {
                path: loose.clone(),
                source,
            })?;
            if n == 0 {
                break;
            }
            writer
                .write_all(&buf[..n])
                .map_err(|source| TenzenError::IoAt {
                    path: loose.clone(),
                    source,
                })?;
            total = total.saturating_add(n as u64);
        }
        Ok(total)
    }

    /// Iterates over every OID currently stored.
    ///
    /// Walks the two-letter fanout and yields one [`ObjectId`] per file.
    /// Skips the `tmp/` directory. Errors are reported per-entry so a
    /// single bad file does not poison the rest of the walk.
    pub fn iter_oids(&self) -> LargeOidIter {
        LargeOidIter::new(self.large_dir.clone())
    }

    /// Removes a large object. Returns `true` if a file was actually
    /// removed, `false` if it was already absent.
    pub fn remove(&self, oid: ObjectId) -> Result<bool, TenzenError> {
        let loose = self.loose_path(oid);
        match fs::remove_file(&loose) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(TenzenError::IoAt {
                path: loose,
                source,
            }),
        }
    }

    /// Size in bytes of the large object on disk, or `None` if absent.
    pub fn size_on_disk(&self, oid: ObjectId) -> Result<Option<u64>, TenzenError> {
        let loose = self.loose_path(oid);
        match fs::metadata(&loose) {
            Ok(meta) => Ok(Some(meta.len())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(TenzenError::IoAt {
                path: loose,
                source,
            }),
        }
    }
}

/// Iterator returned by [`LargeFileStore::iter_oids`].
pub struct LargeOidIter {
    large_dir: PathBuf,
    fanout_iter: Option<fs::ReadDir>,
    current_dir_iter: Option<fs::ReadDir>,
    current_fanout: Option<String>,
}

impl LargeOidIter {
    fn new(large_dir: PathBuf) -> Self {
        Self {
            large_dir,
            fanout_iter: None,
            current_dir_iter: None,
            current_fanout: None,
        }
    }

    fn ensure_fanout_iter(&mut self) -> Result<(), TenzenError> {
        if self.fanout_iter.is_some() {
            return Ok(());
        }
        if !self.large_dir.is_dir() {
            // No store yet; the iterator will short-circuit to None.
            return Ok(());
        }
        let dir = fs::read_dir(&self.large_dir).map_err(|source| TenzenError::IoAt {
            path: self.large_dir.clone(),
            source,
        })?;
        self.fanout_iter = Some(dir);
        Ok(())
    }
}

impl Iterator for LargeOidIter {
    type Item = Result<ObjectId, TenzenError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Err(e) = self.ensure_fanout_iter() {
            return Some(Err(e));
        }
        loop {
            // Drain the current fanout dir before opening the next one.
            if let Some(iter) = self.current_dir_iter.as_mut() {
                match iter.next() {
                    Some(Ok(entry)) => {
                        let name = entry.file_name();
                        let name = name.to_string_lossy();
                        let fanout = self.current_fanout.as_deref().unwrap_or("");
                        // Skip directories — only files name OIDs.
                        let path = entry.path();
                        if path.is_dir() {
                            continue;
                        }
                        let hex = format!("{fanout}{name}");
                        return Some(ObjectId::from_hex(&hex));
                    }
                    Some(Err(source)) => {
                        return Some(Err(TenzenError::IoAt {
                            path: self.large_dir.clone(),
                            source,
                        }));
                    }
                    None => {
                        self.current_dir_iter = None;
                        self.current_fanout = None;
                    }
                }
            }
            // Move to the next fanout dir.
            let fanout_iter = self.fanout_iter.as_mut()?;
            match fanout_iter.next() {
                Some(Ok(entry)) => {
                    let name = entry.file_name();
                    let name = name.to_string_lossy().into_owned();
                    let path = entry.path();
                    // Skip `tmp/` and anything that's not a two-char dir.
                    if name == "tmp" || !path.is_dir() {
                        continue;
                    }
                    if name.len() != 2 {
                        continue;
                    }
                    let inner = match fs::read_dir(&path) {
                        Ok(d) => d,
                        Err(source) => {
                            return Some(Err(TenzenError::IoAt { path, source }));
                        }
                    };
                    self.current_dir_iter = Some(inner);
                    self.current_fanout = Some(name);
                }
                Some(Err(source)) => {
                    return Some(Err(TenzenError::IoAt {
                        path: self.large_dir.clone(),
                        source,
                    }));
                }
                None => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn fresh_store() -> (tempfile::TempDir, LargeFileStore) {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = LargeFileStore::open(tmp.path());
        std::fs::create_dir_all(store.large_dir()).unwrap();
        std::fs::create_dir_all(store.tmp_dir()).unwrap();
        (tmp, store)
    }

    #[test]
    fn write_streaming_round_trips_small_body() {
        let (_tmp, store) = fresh_store();
        let body = b"hello, large world\n";
        let (oid, n) = store.write_streaming(Cursor::new(body)).unwrap();
        assert_eq!(n, body.len() as u64);
        assert_eq!(oid, ObjectId::hash_bytes(body));
        assert!(store.contains(oid));

        let mut out = Vec::new();
        let copied = store.copy_to(oid, &mut out).unwrap();
        assert_eq!(copied, body.len() as u64);
        assert_eq!(out, body);
    }

    #[test]
    fn write_streaming_round_trips_multi_chunk_body() {
        // Larger than STREAM_CHUNK_BYTES so the streaming loop runs
        // through several iterations.
        let (_tmp, store) = fresh_store();
        #[allow(clippy::cast_possible_truncation)]
        let body: Vec<u8> = (0..(STREAM_CHUNK_BYTES * 3 + 17) as u32)
            .map(|i| (i % 251) as u8)
            .collect();
        let (oid, n) = store.write_streaming(Cursor::new(body.clone())).unwrap();
        assert_eq!(n, body.len() as u64);
        assert_eq!(oid, ObjectId::hash_bytes(&body));

        let mut out = Vec::with_capacity(body.len());
        store.copy_to(oid, &mut out).unwrap();
        assert_eq!(out, body);
    }

    #[test]
    fn write_streaming_is_idempotent() {
        let (_tmp, store) = fresh_store();
        let body = b"idempotent";
        let (a, _) = store.write_streaming(Cursor::new(body)).unwrap();
        let (b, _) = store.write_streaming(Cursor::new(body)).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn loose_path_uses_two_letter_fanout() {
        let (_tmp, store) = fresh_store();
        let oid = ObjectId::from_bytes([0xab; 32]);
        let path = store.loose_path(oid);
        assert!(path.parent().unwrap().ends_with("ab"));
        assert_eq!(
            path.file_name().unwrap().to_string_lossy().len(),
            ObjectId::HEX_SIZE - 2
        );
    }

    #[test]
    fn read_missing_returns_object_not_found() {
        let (_tmp, store) = fresh_store();
        let phantom = ObjectId::hash_bytes(b"never written");
        let err = store.read(phantom).unwrap_err();
        assert!(matches!(err, TenzenError::ObjectNotFound { .. }));
    }

    #[test]
    fn remove_returns_whether_removed() {
        let (_tmp, store) = fresh_store();
        let (oid, _) = store.write_streaming(Cursor::new(b"x".to_vec())).unwrap();
        assert!(store.remove(oid).unwrap());
        assert!(!store.contains(oid));
        // Idempotent.
        assert!(!store.remove(oid).unwrap());
    }

    #[test]
    fn iter_oids_lists_what_was_written() {
        let (_tmp, store) = fresh_store();
        let (a, _) = store.write_streaming(Cursor::new(b"a".to_vec())).unwrap();
        let (b, _) = store.write_streaming(Cursor::new(b"b".to_vec())).unwrap();
        let (c, _) = store.write_streaming(Cursor::new(b"c".to_vec())).unwrap();

        let mut listed: Vec<ObjectId> = store.iter_oids().collect::<Result<_, _>>().unwrap();
        listed.sort();
        let mut expected = vec![a, b, c];
        expected.sort();
        assert_eq!(listed, expected);
    }

    #[test]
    fn iter_oids_skips_tmp_directory() {
        let (_tmp, store) = fresh_store();
        // Drop a stray file under tmp; iter should not yield it.
        std::fs::create_dir_all(store.tmp_dir()).unwrap();
        std::fs::write(store.tmp_dir().join("ghost"), b"junk").unwrap();
        let listed: Vec<ObjectId> = store.iter_oids().collect::<Result<_, _>>().unwrap();
        assert!(listed.is_empty());
    }

    #[test]
    fn iter_oids_on_missing_store_is_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = LargeFileStore::open(tmp.path());
        // Note: large_dir does not exist yet.
        let listed: Vec<_> = store.iter_oids().collect::<Result<_, _>>().unwrap();
        assert!(listed.is_empty());
    }

    #[test]
    fn size_on_disk_matches_input() {
        let (_tmp, store) = fresh_store();
        let body = b"size me";
        let (oid, _) = store.write_streaming(Cursor::new(body)).unwrap();
        assert_eq!(store.size_on_disk(oid).unwrap(), Some(body.len() as u64));
        assert_eq!(
            store
                .size_on_disk(ObjectId::hash_bytes(b"not there"))
                .unwrap(),
            None
        );
    }
}
