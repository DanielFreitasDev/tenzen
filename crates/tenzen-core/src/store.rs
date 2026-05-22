//! Object store — loose objects on disk.
//!
//! Layout under `.tenzen/objects/`:
//!
//! * `<first 2 hex chars>/<remaining 62 hex chars>` — one file per object.
//! * `tmp/` — scratch directory used by atomic writes.
//!
//! Phase 1 stores objects **uncompressed** (raw envelope bytes). A future
//! phase can add zlib without touching consumers, since the public API
//! deals in [`Object`] only.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

use crate::error::TenzenError;
use crate::hash::ObjectId;
use crate::io_ctx;
use crate::object::Object;

/// Handle to the `.tenzen/objects/` directory.
#[derive(Clone, Debug)]
pub struct ObjectStore {
    objects_dir: PathBuf,
}

impl ObjectStore {
    /// Opens (does not create) the object store at `<repo_root>/.tenzen/objects`.
    pub fn open(repo_root: &Path) -> Self {
        let objects_dir = repo_root.join(".tenzen").join("objects");
        Self { objects_dir }
    }

    /// Returns the absolute path to the object store directory.
    pub fn objects_dir(&self) -> &Path {
        &self.objects_dir
    }

    /// Path to the temp/scratch directory used by atomic writes.
    pub fn tmp_dir(&self) -> PathBuf {
        self.objects_dir.join("tmp")
    }

    /// Path on disk for a loose object with this OID.
    pub fn loose_path(&self, oid: ObjectId) -> PathBuf {
        let hex = oid.to_hex();
        self.objects_dir.join(&hex[..2]).join(&hex[2..])
    }

    /// Returns true iff the object already exists in the store.
    pub fn contains(&self, oid: ObjectId) -> bool {
        self.loose_path(oid).is_file()
    }

    /// Writes `obj` to the store. Idempotent: a no-op if the OID is
    /// already present. Returns the OID either way.
    pub fn write(&self, obj: &Object) -> Result<ObjectId, TenzenError> {
        let envelope = obj.encode();
        let oid = ObjectId::hash_bytes(&envelope);
        if self.contains(oid) {
            return Ok(oid);
        }
        let loose = self.loose_path(oid);
        if let Some(parent) = loose.parent() {
            io_ctx::create_dir_all(parent)?;
        }
        io_ctx::create_dir_all(&self.tmp_dir())?;

        let mut tmp =
            NamedTempFile::new_in(self.tmp_dir()).map_err(|source| TenzenError::IoAt {
                path: self.tmp_dir(),
                source,
            })?;
        tmp.write_all(&envelope)
            .map_err(|source| TenzenError::IoAt {
                path: tmp.path().to_path_buf(),
                source,
            })?;
        persist_loose_atomic(tmp, &loose)?;
        Ok(oid)
    }

    /// Reads and decodes an object by OID.
    pub fn read(&self, oid: ObjectId) -> Result<Object, TenzenError> {
        let loose = self.loose_path(oid);
        if !loose.is_file() {
            return Err(TenzenError::ObjectNotFound { oid: oid.to_hex() });
        }
        let bytes = io_ctx::read(&loose)?;
        Object::decode(&bytes)
    }

    /// Iterates over every loose-object OID currently in the store.
    ///
    /// Walks the two-letter fanout and yields one [`ObjectId`] per
    /// file. Skips the `tmp/` directory.
    pub fn iter_oids(&self) -> LooseOidIter {
        LooseOidIter::new(self.objects_dir.clone())
    }

    /// Removes a loose object. Returns `true` if a file was actually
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
}

/// Iterator returned by [`ObjectStore::iter_oids`].
pub struct LooseOidIter {
    objects_dir: PathBuf,
    fanout_iter: Option<fs::ReadDir>,
    current_dir_iter: Option<fs::ReadDir>,
    current_fanout: Option<String>,
}

impl LooseOidIter {
    fn new(objects_dir: PathBuf) -> Self {
        Self {
            objects_dir,
            fanout_iter: None,
            current_dir_iter: None,
            current_fanout: None,
        }
    }

    fn ensure_fanout_iter(&mut self) -> Result<(), TenzenError> {
        if self.fanout_iter.is_some() {
            return Ok(());
        }
        if !self.objects_dir.is_dir() {
            return Ok(());
        }
        let dir = fs::read_dir(&self.objects_dir).map_err(|source| TenzenError::IoAt {
            path: self.objects_dir.clone(),
            source,
        })?;
        self.fanout_iter = Some(dir);
        Ok(())
    }
}

impl Iterator for LooseOidIter {
    type Item = Result<ObjectId, TenzenError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Err(e) = self.ensure_fanout_iter() {
            return Some(Err(e));
        }
        loop {
            if let Some(iter) = self.current_dir_iter.as_mut() {
                match iter.next() {
                    Some(Ok(entry)) => {
                        let name = entry.file_name();
                        let name = name.to_string_lossy();
                        let path = entry.path();
                        if path.is_dir() {
                            continue;
                        }
                        let fanout = self.current_fanout.as_deref().unwrap_or("");
                        let hex = format!("{fanout}{name}");
                        return Some(ObjectId::from_hex(&hex));
                    }
                    Some(Err(source)) => {
                        return Some(Err(TenzenError::IoAt {
                            path: self.objects_dir.clone(),
                            source,
                        }));
                    }
                    None => {
                        self.current_dir_iter = None;
                        self.current_fanout = None;
                    }
                }
            }
            let fanout_iter = self.fanout_iter.as_mut()?;
            match fanout_iter.next() {
                Some(Ok(entry)) => {
                    let name = entry.file_name();
                    let name = name.to_string_lossy().into_owned();
                    let path = entry.path();
                    if name == "tmp" || !path.is_dir() || name.len() != 2 {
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
                        path: self.objects_dir.clone(),
                        source,
                    }));
                }
                None => return None,
            }
        }
    }
}

/// Atomically rename `tmp` into `dest`, fsyncing first.
///
/// On the rare race where two writers landed the same destination
/// concurrently, the second writer's tempfile is dropped silently —
/// both intended the same result. Errors only when the destination
/// is genuinely missing after the rename attempt.
pub(crate) fn persist_loose_atomic(
    tmp: NamedTempFile,
    dest: &Path,
) -> Result<(), TenzenError> {
    tmp.as_file()
        .sync_all()
        .map_err(|source| TenzenError::IoAt {
            path: tmp.path().to_path_buf(),
            source,
        })?;
    match tmp.persist(dest) {
        Ok(_) => Ok(()),
        Err(persist_err) => {
            if dest.is_file() {
                Ok(())
            } else {
                Err(TenzenError::IoAt {
                    path: dest.to_path_buf(),
                    source: persist_err.error,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::Blob;

    fn setup() -> (tempfile::TempDir, ObjectStore) {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = ObjectStore::open(tmp.path());
        std::fs::create_dir_all(store.objects_dir()).unwrap();
        std::fs::create_dir_all(store.tmp_dir()).unwrap();
        (tmp, store)
    }

    #[test]
    fn write_then_read_round_trips_a_blob() {
        let (_tmp, store) = setup();
        let obj = Object::Blob(Blob::new(b"hello\n".to_vec()));
        let oid = store.write(&obj).unwrap();
        assert!(store.contains(oid));
        let round = store.read(oid).unwrap();
        assert_eq!(round, obj);
    }

    #[test]
    fn write_is_idempotent() {
        let (_tmp, store) = setup();
        let obj = Object::Blob(Blob::new(b"x".to_vec()));
        let a = store.write(&obj).unwrap();
        let b = store.write(&obj).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn read_missing_object_errors() {
        let (_tmp, store) = setup();
        let phantom = ObjectId::hash_bytes(b"never written");
        let err = store.read(phantom).unwrap_err();
        assert!(matches!(err, TenzenError::ObjectNotFound { .. }));
    }

    #[test]
    fn loose_path_uses_two_letter_fanout() {
        let (_tmp, store) = setup();
        let oid = ObjectId::from_bytes([0xab; 32]);
        let path = store.loose_path(oid);
        assert!(path.parent().unwrap().ends_with("ab"));
        assert_eq!(
            path.file_name().unwrap().to_string_lossy().len(),
            ObjectId::HEX_SIZE - 2
        );
    }
}
