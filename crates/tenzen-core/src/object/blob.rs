//! Blob — raw file contents.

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
}
