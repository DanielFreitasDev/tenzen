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
        tmp.as_file()
            .sync_all()
            .map_err(|source| TenzenError::IoAt {
                path: tmp.path().to_path_buf(),
                source,
            })?;
        // `persist` does the atomic rename. On the rare race where two
        // writers landed the same OID concurrently, the second write's
        // tempfile is dropped silently — both intended the same result.
        match tmp.persist(&loose) {
            Ok(_) => Ok(oid),
            Err(persist_err) => {
                if loose.is_file() {
                    Ok(oid)
                } else {
                    Err(TenzenError::IoAt {
                        path: loose,
                        source: persist_err.error,
                    })
                }
            }
        }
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
