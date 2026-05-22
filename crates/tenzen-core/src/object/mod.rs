//! Tenzen object model — `blob`, `tree`, `commit`.
//!
//! Object encoding follows the same envelope shape Git uses (so that a
//! future "write Git-compatible loose objects" code path is mostly a
//! compression change), but Tenzen hashes the envelope with SHA-256 and
//! stores it **uncompressed** in Phase 1.
//!
//! Envelope: `<kind> SP <size_decimal> NUL <body>`.

pub mod blob;
pub mod commit;
pub mod tree;

use crate::error::TenzenError;
use crate::hash::ObjectId;

pub use blob::{is_large_pointer, Blob, LargePointer, LARGE_POINTER_MAGIC};
pub use commit::{Commit, CommitAuthor};
pub use tree::{Tree, TreeEntry, TreeEntryMode};

/// One of the three Tenzen object kinds.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum ObjectKind {
    /// Blob — raw file contents.
    Blob,
    /// Tree — directory listing.
    Tree,
    /// Commit — snapshot reference plus metadata.
    Commit,
}

impl ObjectKind {
    /// Returns the canonical ASCII keyword (`"blob"`, `"tree"`, `"commit"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::Tree => "tree",
            Self::Commit => "commit",
        }
    }

    /// Parses a kind keyword from the envelope header.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, TenzenError> {
        match bytes {
            b"blob" => Ok(Self::Blob),
            b"tree" => Ok(Self::Tree),
            b"commit" => Ok(Self::Commit),
            _ => Err(TenzenError::InvalidObject {
                context: "object header".to_string(),
                reason: format!("unknown kind {:?}", String::from_utf8_lossy(bytes)),
            }),
        }
    }
}

/// A typed Tenzen object — blob, tree, or commit.
///
/// `Commit` is larger than the other variants since Phase 7 (signatures
/// can run to a few hundred bytes), but boxing it would ripple through
/// every call-site that pattern-matches on `Object::Commit(_)`. The
/// enum is constructed per-object during write/read, so the size
/// trade-off is acceptable.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Object {
    /// File contents.
    Blob(Blob),
    /// Directory listing.
    Tree(Tree),
    /// Commit metadata.
    Commit(Commit),
}

impl Object {
    /// Returns the object kind tag.
    pub fn kind(&self) -> ObjectKind {
        match self {
            Self::Blob(_) => ObjectKind::Blob,
            Self::Tree(_) => ObjectKind::Tree,
            Self::Commit(_) => ObjectKind::Commit,
        }
    }

    /// Encodes the object as `<kind> SP <size> NUL <body>` — the bytes
    /// that get hashed to produce the OID and stored on disk.
    pub fn encode(&self) -> Vec<u8> {
        let body = match self {
            Self::Blob(b) => b.encode_body().to_vec(),
            Self::Tree(t) => t.encode_body(),
            Self::Commit(c) => c.encode_body(),
        };
        encode_with_header(self.kind(), &body)
    }

    /// Hashes [`encode`](Self::encode) and returns the resulting [`ObjectId`].
    pub fn oid(&self) -> ObjectId {
        ObjectId::hash_bytes(&self.encode())
    }

    /// Parses an object from its envelope-wrapped representation.
    pub fn decode(bytes: &[u8]) -> Result<Self, TenzenError> {
        let (kind, body) = split_header(bytes)?;
        match kind {
            ObjectKind::Blob => Ok(Self::Blob(Blob::decode_body(body))),
            ObjectKind::Tree => Ok(Self::Tree(Tree::decode_body(body)?)),
            ObjectKind::Commit => Ok(Self::Commit(Commit::decode_body(body)?)),
        }
    }
}

/// Builds an envelope from a kind tag and its already-encoded body.
pub(crate) fn encode_with_header(kind: ObjectKind, body: &[u8]) -> Vec<u8> {
    let kind_str = kind.as_str();
    let size = body.len().to_string();
    let mut out = Vec::with_capacity(kind_str.len() + 1 + size.len() + 1 + body.len());
    out.extend_from_slice(kind_str.as_bytes());
    out.push(b' ');
    out.extend_from_slice(size.as_bytes());
    out.push(0);
    out.extend_from_slice(body);
    out
}

/// Splits the envelope into its kind tag and body. Validates the declared
/// size matches the body length.
pub(crate) fn split_header(bytes: &[u8]) -> Result<(ObjectKind, &[u8]), TenzenError> {
    let space =
        bytes
            .iter()
            .position(|&b| b == b' ')
            .ok_or_else(|| TenzenError::InvalidObject {
                context: "object header".to_string(),
                reason: "missing space after kind".to_string(),
            })?;
    let nul = bytes[space + 1..]
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| TenzenError::InvalidObject {
            context: "object header".to_string(),
            reason: "missing NUL terminator".to_string(),
        })?
        + space
        + 1;

    let kind = ObjectKind::from_bytes(&bytes[..space])?;
    let size_str =
        std::str::from_utf8(&bytes[space + 1..nul]).map_err(|_| TenzenError::InvalidObject {
            context: "object header".to_string(),
            reason: "size is not valid UTF-8".to_string(),
        })?;
    let declared_size: usize = size_str.parse().map_err(|_| TenzenError::InvalidObject {
        context: "object header".to_string(),
        reason: format!("size {size_str:?} is not a non-negative integer"),
    })?;
    let body = &bytes[nul + 1..];
    if body.len() != declared_size {
        return Err(TenzenError::InvalidObject {
            context: "object header".to_string(),
            reason: format!(
                "declared size {declared_size} but body is {} bytes",
                body.len()
            ),
        });
    }
    Ok((kind, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_round_trip_through_envelope() {
        let blob = Object::Blob(Blob::new(b"hello\n".to_vec()));
        let bytes = blob.encode();
        let decoded = Object::decode(&bytes).unwrap();
        assert_eq!(decoded, blob);
    }

    #[test]
    fn empty_blob_oid_is_deterministic() {
        let blob = Object::Blob(Blob::new(Vec::new()));
        // SHA-256("blob 0\0") — written down once so a future
        // accidental encoder change shows up loudly.
        assert_eq!(
            blob.oid().to_hex(),
            "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
        );
    }

    #[test]
    fn decode_rejects_size_mismatch() {
        let mut bytes = b"blob 99\0hi".to_vec();
        // The declared size is 99 but the body is 2 bytes.
        let err = Object::decode(&bytes).unwrap_err();
        assert!(err.to_string().contains("declared size"));
        // sanity: fixing the size makes the decode succeed.
        bytes = b"blob 2\0hi".to_vec();
        assert!(Object::decode(&bytes).is_ok());
    }

    #[test]
    fn unknown_kind_is_rejected() {
        let bytes = b"foo 0\0".to_vec();
        let err = Object::decode(&bytes).unwrap_err();
        assert!(err.to_string().contains("unknown kind"));
    }
}
