//! Thin wrappers around [`std::fs`] that attach a [`PathBuf`] context to
//! every I/O failure.
//!
//! Use these inside `tenzen-core` instead of calling [`std::fs`] directly.
//! The resulting [`TenzenError::IoAt`] makes diagnostics far more useful
//! than the path-less default `std::io::Error` printout.

use std::fs::{self, Metadata, ReadDir};
use std::io;
use std::path::Path;

use crate::error::TenzenError;

/// Reads a file as raw bytes.
pub(crate) fn read(path: &Path) -> Result<Vec<u8>, TenzenError> {
    fs::read(path).map_err(|source| io_at(path, source))
}

/// Reads a UTF-8 text file.
pub(crate) fn read_to_string(path: &Path) -> Result<String, TenzenError> {
    fs::read_to_string(path).map_err(|source| io_at(path, source))
}

/// Writes `bytes` to `path`, overwriting any existing file.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<(), TenzenError> {
    fs::write(path, bytes).map_err(|source| io_at(path, source))
}

/// Creates `path` and every ancestor directory that does not yet exist.
pub(crate) fn create_dir_all(path: &Path) -> Result<(), TenzenError> {
    fs::create_dir_all(path).map_err(|source| io_at(path, source))
}

/// Fetches metadata, **not** following symlinks.
pub(crate) fn symlink_metadata(path: &Path) -> Result<Metadata, TenzenError> {
    fs::symlink_metadata(path).map_err(|source| io_at(path, source))
}

/// Iterates over directory entries.
pub(crate) fn read_dir(path: &Path) -> Result<ReadDir, TenzenError> {
    fs::read_dir(path).map_err(|source| io_at(path, source))
}

/// Returns whether `path` exists, propagating non-"NotFound" errors.
pub(crate) fn try_exists(path: &Path) -> Result<bool, TenzenError> {
    path.try_exists().map_err(|source| io_at(path, source))
}

fn io_at(path: &Path, source: io::Error) -> TenzenError {
    TenzenError::IoAt {
        path: path.to_path_buf(),
        source,
    }
}
