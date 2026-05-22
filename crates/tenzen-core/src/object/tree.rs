//! Tree — directory listing with sorted entries.
//!
//! Entries are encoded as `<octal_mode> SP <name> NUL <32 raw OID bytes>`
//! concatenated. Sort order matches Git's quirk where a subtree's name
//! sorts as if it had a trailing `/` appended — see [`tree_sort_key`].

use crate::error::TenzenError;
use crate::hash::ObjectId;

/// File-mode classification for a tree entry.
#[derive(
    Copy, Clone, PartialEq, Eq, Debug, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum TreeEntryMode {
    /// Regular file, non-executable.
    File,
    /// Regular file with the executable bit set.
    Executable,
    /// Subtree (i.e. nested directory).
    Tree,
}

impl TreeEntryMode {
    /// ASCII octal representation as it appears on disk.
    pub fn as_octal(self) -> &'static str {
        match self {
            Self::File => "100644",
            Self::Executable => "100755",
            Self::Tree => "40000",
        }
    }

    /// Parses the octal representation from the wire format.
    pub fn from_octal(bytes: &[u8]) -> Result<Self, TenzenError> {
        match bytes {
            b"100644" => Ok(Self::File),
            b"100755" => Ok(Self::Executable),
            b"40000" => Ok(Self::Tree),
            other => Err(TenzenError::InvalidObject {
                context: "tree entry".to_string(),
                reason: format!("unknown mode {:?}", String::from_utf8_lossy(other)),
            }),
        }
    }

    /// Returns `true` when this entry points at a subtree.
    pub fn is_tree(self) -> bool {
        matches!(self, Self::Tree)
    }
}

/// A single entry in a [`Tree`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    /// File-mode classification.
    pub mode: TreeEntryMode,
    /// Single path component — no `/` allowed.
    pub name: String,
    /// OID of the referenced blob or subtree.
    pub oid: ObjectId,
}

/// An entire tree object (a list of [`TreeEntry`] sorted by Git's rule).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Tree {
    /// Entries, sorted on encode by Git's tree-sort rule (subtrees get
    /// an implicit trailing `/`).
    pub entries: Vec<TreeEntry>,
}

impl Tree {
    /// Wraps `entries` in a tree. Sorting happens on [`encode_body`](Self::encode_body).
    pub fn new(entries: Vec<TreeEntry>) -> Self {
        Self { entries }
    }

    /// Encodes the tree body, sorting entries first.
    pub fn encode_body(&self) -> Vec<u8> {
        let mut sorted = self.entries.clone();
        sorted.sort_by(|a, b| tree_sort_key(&a.name, a.mode).cmp(&tree_sort_key(&b.name, b.mode)));
        let mut out = Vec::with_capacity(sorted.len() * 40);
        for entry in &sorted {
            out.extend_from_slice(entry.mode.as_octal().as_bytes());
            out.push(b' ');
            out.extend_from_slice(entry.name.as_bytes());
            out.push(0);
            out.extend_from_slice(entry.oid.as_bytes());
        }
        out
    }

    /// Decodes a tree body from its on-disk byte representation.
    pub fn decode_body(mut bytes: &[u8]) -> Result<Self, TenzenError> {
        let mut entries = Vec::new();
        while !bytes.is_empty() {
            let space = bytes.iter().position(|&b| b == b' ').ok_or_else(|| {
                TenzenError::InvalidObject {
                    context: "tree body".to_string(),
                    reason: "missing space after mode".to_string(),
                }
            })?;
            let mode = TreeEntryMode::from_octal(&bytes[..space])?;
            bytes = &bytes[space + 1..];

            let nul =
                bytes
                    .iter()
                    .position(|&b| b == 0)
                    .ok_or_else(|| TenzenError::InvalidObject {
                        context: "tree body".to_string(),
                        reason: "missing NUL after name".to_string(),
                    })?;
            let name =
                std::str::from_utf8(&bytes[..nul]).map_err(|_| TenzenError::InvalidObject {
                    context: "tree body".to_string(),
                    reason: "name is not valid UTF-8".to_string(),
                })?;
            if name.is_empty() || name.contains('/') {
                return Err(TenzenError::InvalidObject {
                    context: "tree body".to_string(),
                    reason: format!("invalid entry name {name:?}"),
                });
            }
            bytes = &bytes[nul + 1..];

            if bytes.len() < ObjectId::SIZE {
                return Err(TenzenError::InvalidObject {
                    context: "tree body".to_string(),
                    reason: "truncated OID".to_string(),
                });
            }
            let mut oid_bytes = [0u8; ObjectId::SIZE];
            oid_bytes.copy_from_slice(&bytes[..ObjectId::SIZE]);
            bytes = &bytes[ObjectId::SIZE..];

            entries.push(TreeEntry {
                mode,
                name: name.to_string(),
                oid: ObjectId::from_bytes(oid_bytes),
            });
        }
        Ok(Self { entries })
    }
}

/// Git's tree sort comparator: subtrees compare as if their name had a
/// trailing `/` appended. This means a file `foo` and a subtree `foo` sort
/// as `foo` < `foo/`, so the file precedes the subtree.
pub(crate) fn tree_sort_key(name: &str, mode: TreeEntryMode) -> Vec<u8> {
    let mut key = name.as_bytes().to_vec();
    if mode.is_tree() {
        key.push(b'/');
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(byte: u8) -> ObjectId {
        ObjectId::from_bytes([byte; 32])
    }

    #[test]
    fn round_trip_simple_tree() {
        let tree = Tree::new(vec![
            TreeEntry {
                mode: TreeEntryMode::File,
                name: "a.txt".into(),
                oid: oid(1),
            },
            TreeEntry {
                mode: TreeEntryMode::Tree,
                name: "sub".into(),
                oid: oid(2),
            },
        ]);
        let encoded = tree.encode_body();
        let decoded = Tree::decode_body(&encoded).unwrap();
        assert_eq!(decoded, tree);
    }

    #[test]
    fn entries_sort_with_subtree_slash_rule() {
        // Pre-sort order is arbitrary; encoding must canonicalise.
        let tree = Tree::new(vec![
            TreeEntry {
                mode: TreeEntryMode::Tree,
                name: "foo".into(),
                oid: oid(3),
            },
            TreeEntry {
                mode: TreeEntryMode::File,
                name: "foo.txt".into(),
                oid: oid(4),
            },
            TreeEntry {
                mode: TreeEntryMode::File,
                name: "foo".into(),
                oid: oid(5),
            },
        ]);
        let decoded = Tree::decode_body(&tree.encode_body()).unwrap();
        // Byte-wise: '.' is 0x2e and '/' is 0x2f, so the keys sort as
        //   "foo" < "foo.txt" < "foo/"
        // i.e. file "foo" first, file "foo.txt" next, subtree "foo" last.
        // This is the same surprising-but-correct order Git produces.
        assert_eq!(decoded.entries[0].name, "foo");
        assert_eq!(decoded.entries[0].mode, TreeEntryMode::File);
        assert_eq!(decoded.entries[1].name, "foo.txt");
        assert_eq!(decoded.entries[1].mode, TreeEntryMode::File);
        assert_eq!(decoded.entries[2].name, "foo");
        assert_eq!(decoded.entries[2].mode, TreeEntryMode::Tree);
    }

    #[test]
    fn rejects_entry_with_slash_in_name() {
        let mut body = Vec::new();
        body.extend_from_slice(b"100644 a/b\0");
        body.extend_from_slice(&[0u8; 32]);
        let err = Tree::decode_body(&body).unwrap_err();
        assert!(err.to_string().contains("invalid entry name"));
    }

    #[test]
    fn rejects_unknown_mode() {
        let mut body = Vec::new();
        body.extend_from_slice(b"123456 file\0");
        body.extend_from_slice(&[0u8; 32]);
        let err = Tree::decode_body(&body).unwrap_err();
        assert!(err.to_string().contains("unknown mode"));
    }
}
