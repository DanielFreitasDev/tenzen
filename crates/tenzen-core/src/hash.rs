//! Content-addressable hashing for Tenzen objects.
//!
//! Tenzen uses SHA-256 for all object identifiers. This module provides
//! [`ObjectId`] — a fixed 32-byte newtype with hex codec and the usual
//! traits — and [`Hasher`], a streaming wrapper around [`sha2::Sha256`].

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::Digest;

use crate::error::TenzenError;

/// SHA-256 identifier of a Tenzen object.
///
/// Stored as the 32 raw hash bytes. Use [`ObjectId::to_hex`] / [`fmt::Display`]
/// for the 64-char lowercase hex form, and [`ObjectId::from_hex`] / [`FromStr`]
/// to parse it back.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct ObjectId([u8; 32]);

impl ObjectId {
    /// Number of bytes in the raw hash.
    pub const SIZE: usize = 32;

    /// Number of hex characters in the textual form (`2 * SIZE`).
    pub const HEX_SIZE: usize = 64;

    /// Wraps an already-computed 32-byte hash.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the raw 32-byte hash.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Renders the hash as a 64-character lowercase hex string.
    pub fn to_hex(&self) -> String {
        let mut out = String::with_capacity(Self::HEX_SIZE);
        for byte in &self.0 {
            // Two-digit lowercase hex; `write!` keeps clippy happy under
            // `format_push_string`.
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
        }
        out
    }

    /// Parses a 64-character lowercase or uppercase hex string.
    pub fn from_hex(s: &str) -> Result<Self, TenzenError> {
        if s.len() != Self::HEX_SIZE {
            return Err(TenzenError::InvalidObject {
                context: "ObjectId::from_hex".to_string(),
                reason: format!("expected {} hex chars, got {}", Self::HEX_SIZE, s.len()),
            });
        }
        let mut out = [0u8; Self::SIZE];
        for (i, chunk) in s.as_bytes().chunks_exact(2).enumerate() {
            out[i] = decode_hex_byte(chunk[0], chunk[1])?;
        }
        Ok(Self(out))
    }

    /// One-shot helper: SHA-256 of `bytes` as an [`ObjectId`].
    pub fn hash_bytes(bytes: &[u8]) -> Self {
        let mut hasher = Hasher::new();
        hasher.update(bytes);
        hasher.finalize()
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectId({})", self.to_hex())
    }
}

impl FromStr for ObjectId {
    type Err = TenzenError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_hex(s)
    }
}

impl Serialize for ObjectId {
    fn serialize<S>(&self, ser: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        ser.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ObjectId {
    fn deserialize<D>(de: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(de)?;
        Self::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

/// Streaming SHA-256 hasher.
///
/// Use [`Hasher::update`] repeatedly and call [`Hasher::finalize`] to
/// produce the final [`ObjectId`].
pub struct Hasher(sha2::Sha256);

impl Hasher {
    /// Returns a fresh hasher with no input fed yet.
    pub fn new() -> Self {
        Self(sha2::Sha256::new())
    }

    /// Feeds another chunk of bytes into the hash state.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// Consumes the hasher and returns the final [`ObjectId`].
    pub fn finalize(self) -> ObjectId {
        let digest = self.0.finalize();
        let mut out = [0u8; ObjectId::SIZE];
        out.copy_from_slice(digest.as_slice());
        ObjectId(out)
    }
}

impl Default for Hasher {
    fn default() -> Self {
        Self::new()
    }
}

fn decode_hex_byte(hi: u8, lo: u8) -> Result<u8, TenzenError> {
    let hi = decode_hex_nibble(hi)?;
    let lo = decode_hex_nibble(lo)?;
    Ok((hi << 4) | lo)
}

fn decode_hex_nibble(c: u8) -> Result<u8, TenzenError> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        _ => Err(TenzenError::InvalidObject {
            context: "ObjectId::from_hex".to_string(),
            reason: format!("non-hex character {:?}", char::from(c)),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SHA-256("") — the well-known constant; useful as a sanity check.
    const EMPTY_SHA256_HEX: &str =
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn empty_input_hash_matches_known_constant() {
        let oid = ObjectId::hash_bytes(b"");
        assert_eq!(oid.to_hex(), EMPTY_SHA256_HEX);
    }

    #[test]
    fn streaming_matches_one_shot() {
        let mut h = Hasher::new();
        h.update(b"hel");
        h.update(b"lo\n");
        let streamed = h.finalize();

        let one_shot = ObjectId::hash_bytes(b"hello\n");
        assert_eq!(streamed, one_shot);
    }

    #[test]
    fn hex_round_trip() {
        let oid = ObjectId::hash_bytes(b"round-trip me");
        let hex = oid.to_hex();
        let parsed: ObjectId = hex.parse().unwrap();
        assert_eq!(parsed, oid);
    }

    #[test]
    fn from_hex_rejects_wrong_length() {
        let err = ObjectId::from_hex("deadbeef").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("invalid object"), "got: {msg}");
    }

    #[test]
    fn from_hex_rejects_non_hex_characters() {
        let mut s = String::from("g");
        s.push_str(&"0".repeat(63));
        assert!(ObjectId::from_hex(&s).is_err());
    }

    #[test]
    fn from_hex_accepts_uppercase() {
        let lower = ObjectId::hash_bytes(b"x").to_hex();
        let upper = lower.to_uppercase();
        let from_lower = ObjectId::from_hex(&lower).unwrap();
        let from_upper = ObjectId::from_hex(&upper).unwrap();
        assert_eq!(from_lower, from_upper);
    }

    #[test]
    fn display_and_debug_show_hex() {
        let oid = ObjectId::hash_bytes(b"");
        assert_eq!(format!("{oid}"), EMPTY_SHA256_HEX);
        assert!(format!("{oid:?}").contains(EMPTY_SHA256_HEX));
    }

    #[test]
    fn ordering_is_lexicographic_on_bytes() {
        let a = ObjectId::from_bytes([0u8; 32]);
        let b = ObjectId::from_bytes([1u8; 32]);
        assert!(a < b);
    }
}
