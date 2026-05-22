//! Blob — raw file contents, plus the large-file pointer encoding.
//!
//! A *pointer blob* is just a regular [`Blob`] whose body starts with the
//! magic line `tenzen-large v1\n` and follows a fixed three-line schema.
//! The envelope (`blob <size> NUL <body>`) is unchanged, so pointer
//! blobs round-trip through the object store, Git interop, and the
//! index without any schema bump. The detection is content-based: see
//! [`LargePointer::parse`] and [`is_large_pointer`].

use std::str::FromStr;

use crate::error::TenzenError;
use crate::hash::ObjectId;

/// A blob holds the verbatim bytes of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    /// Raw file contents.
    pub data: Vec<u8>,
}

impl Blob {
    /// Wraps `data` in a blob.
    pub fn new(data: Vec<u8>) -> Self {
        Self { data }
    }

    /// Returns the blob body as raw bytes (identical to `&self.data`).
    pub fn encode_body(&self) -> &[u8] {
        &self.data
    }

    /// Decodes a blob body — just keeps the bytes verbatim.
    pub fn decode_body(bytes: &[u8]) -> Self {
        Self {
            data: bytes.to_vec(),
        }
    }
}

/// Magic prefix that identifies a Tenzen large-file pointer blob.
///
/// The presence of this prefix is a *necessary* but not sufficient
/// signal: callers must run [`LargePointer::parse`] before treating
/// a blob as a pointer, since the rest of the schema also has to
/// validate.
pub const LARGE_POINTER_MAGIC: &[u8] = b"tenzen-large v1\n";

/// Parsed contents of a large-file pointer blob.
///
/// The pointer body schema is exactly:
///
/// ```text
/// tenzen-large v1\n
/// content-hash <64-hex>\n
/// size <decimal>\n
/// ```
///
/// with no trailing bytes. Pointer OIDs are deterministic for a given
/// `(content_hash, size)` pair because the encoding is fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LargePointer {
    /// SHA-256 of the raw file bytes, as stored in the large-file store.
    pub content_hash: ObjectId,
    /// Size in bytes of the raw file content.
    pub size: u64,
}

impl LargePointer {
    /// Cheap check: does this blob begin with the pointer magic?
    ///
    /// Returns `false` for any blob whose body does not start with
    /// [`LARGE_POINTER_MAGIC`]. A `true` result still requires
    /// [`LargePointer::parse`] to validate the full schema.
    pub fn has_magic(blob: &Blob) -> bool {
        blob.data.starts_with(LARGE_POINTER_MAGIC)
    }

    /// Parses a pointer blob.
    ///
    /// Returns:
    /// - `Ok(None)` — the blob is plain data (no pointer magic).
    /// - `Ok(Some(pointer))` — the blob is a well-formed pointer.
    /// - `Err(_)` — the blob has the magic prefix but the rest of the
    ///   schema is malformed. Treat as a corrupt pointer; do not fall
    ///   back to "this is data" because that would silently materialise
    ///   the magic bytes as a working-tree file.
    pub fn parse(blob: &Blob) -> Result<Option<Self>, TenzenError> {
        if !Self::has_magic(blob) {
            return Ok(None);
        }
        let rest = &blob.data[LARGE_POINTER_MAGIC.len()..];
        let text = std::str::from_utf8(rest).map_err(|_| invalid("body is not valid UTF-8"))?;

        // Body must consist of exactly two newline-terminated lines:
        // "content-hash <hex>\n" then "size <decimal>\n". No extras.
        let (hash_line, after_hash) =
            split_line(text).ok_or_else(|| invalid("missing hash line"))?;
        let (size_line, tail) =
            split_line(after_hash).ok_or_else(|| invalid("missing size line"))?;
        if !tail.is_empty() {
            return Err(invalid("trailing bytes after size line"));
        }

        let hash_hex = hash_line
            .strip_prefix("content-hash ")
            .ok_or_else(|| invalid("hash line missing 'content-hash ' prefix"))?;
        let content_hash = ObjectId::from_hex(hash_hex)?;

        let size_str = size_line
            .strip_prefix("size ")
            .ok_or_else(|| invalid("size line missing 'size ' prefix"))?;
        let size = u64::from_str(size_str).map_err(|_| invalid("size is not a u64"))?;

        Ok(Some(Self { content_hash, size }))
    }

    /// Encodes the pointer as a [`Blob`].
    pub fn to_blob(self) -> Blob {
        let mut body = Vec::with_capacity(LARGE_POINTER_MAGIC.len() + 96);
        body.extend_from_slice(LARGE_POINTER_MAGIC);
        body.extend_from_slice(b"content-hash ");
        body.extend_from_slice(self.content_hash.to_hex().as_bytes());
        body.push(b'\n');
        body.extend_from_slice(b"size ");
        body.extend_from_slice(self.size.to_string().as_bytes());
        body.push(b'\n');
        Blob::new(body)
    }
}

/// Free-function alias for [`LargePointer::has_magic`]. Useful at call
/// sites that only need the cheap check.
pub fn is_large_pointer(blob: &Blob) -> bool {
    LargePointer::has_magic(blob)
}

/// Splits `text` at the first `'\n'`. Returns `(line_without_newline, rest)`
/// or `None` if there is no newline.
fn split_line(text: &str) -> Option<(&str, &str)> {
    let n = text.find('\n')?;
    Some((&text[..n], &text[n + 1..]))
}

fn invalid(reason: &'static str) -> TenzenError {
    TenzenError::InvalidObject {
        context: "large-file pointer".to_string(),
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_preserves_bytes() {
        let blob = Blob::new(b"contents\nhere\n".to_vec());
        let bytes = blob.encode_body().to_vec();
        let back = Blob::decode_body(&bytes);
        assert_eq!(blob, back);
    }

    #[test]
    fn pointer_round_trip() {
        let pointer = LargePointer {
            content_hash: ObjectId::hash_bytes(b"large-file-contents"),
            size: 1_234_567,
        };
        let blob = pointer.to_blob();
        assert!(LargePointer::has_magic(&blob));
        assert_eq!(LargePointer::parse(&blob).unwrap(), Some(pointer));
    }

    #[test]
    fn parse_returns_none_for_plain_data() {
        let blob = Blob::new(b"hello, world\n".to_vec());
        assert!(!LargePointer::has_magic(&blob));
        assert_eq!(LargePointer::parse(&blob).unwrap(), None);
    }

    #[test]
    fn parse_rejects_magic_with_trailing_data() {
        // Magic + correct fields + a stray extra line — must not be
        // accepted as a pointer, otherwise materialisation would lose
        // the extra bytes.
        let mut body = LARGE_POINTER_MAGIC.to_vec();
        body.extend_from_slice(b"content-hash ");
        body.extend_from_slice(ObjectId::hash_bytes(b"x").to_hex().as_bytes());
        body.push(b'\n');
        body.extend_from_slice(b"size 5\n");
        body.extend_from_slice(b"extra\n");
        let blob = Blob::new(body);
        assert!(LargePointer::parse(&blob).is_err());
    }

    #[test]
    fn parse_rejects_magic_with_missing_lines() {
        let blob = Blob::new(LARGE_POINTER_MAGIC.to_vec());
        assert!(LargePointer::parse(&blob).is_err());
    }

    #[test]
    fn parse_rejects_malformed_hash() {
        let mut body = LARGE_POINTER_MAGIC.to_vec();
        body.extend_from_slice(b"content-hash notreallyhex\n");
        body.extend_from_slice(b"size 1\n");
        let blob = Blob::new(body);
        assert!(LargePointer::parse(&blob).is_err());
    }

    #[test]
    fn parse_rejects_malformed_size() {
        let mut body = LARGE_POINTER_MAGIC.to_vec();
        body.extend_from_slice(b"content-hash ");
        body.extend_from_slice(ObjectId::hash_bytes(b"x").to_hex().as_bytes());
        body.push(b'\n');
        body.extend_from_slice(b"size notanumber\n");
        let blob = Blob::new(body);
        assert!(LargePointer::parse(&blob).is_err());
    }

    #[test]
    fn parse_rejects_swapped_lines() {
        // size first, content-hash second — should not parse.
        let mut body = LARGE_POINTER_MAGIC.to_vec();
        body.extend_from_slice(b"size 5\n");
        body.extend_from_slice(b"content-hash ");
        body.extend_from_slice(ObjectId::hash_bytes(b"x").to_hex().as_bytes());
        body.push(b'\n');
        let blob = Blob::new(body);
        assert!(LargePointer::parse(&blob).is_err());
    }

    #[test]
    fn near_miss_magic_is_not_a_pointer() {
        // Almost-magic prefix (different version) is treated as data.
        let blob = Blob::new(b"tenzen-large v2\n...\n".to_vec());
        assert!(!LargePointer::has_magic(&blob));
        assert_eq!(LargePointer::parse(&blob).unwrap(), None);
    }

    #[test]
    fn pointer_oid_is_deterministic() {
        let pointer = LargePointer {
            content_hash: ObjectId::from_bytes([0xab; 32]),
            size: 42,
        };
        let oid_a = crate::object::Object::Blob(pointer.to_blob()).oid();
        let oid_b = crate::object::Object::Blob(pointer.to_blob()).oid();
        assert_eq!(oid_a, oid_b);
    }
}
