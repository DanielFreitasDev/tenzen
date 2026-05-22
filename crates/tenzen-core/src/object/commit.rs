//! Commit — a snapshot of a tree plus authorship metadata.
//!
//! Body format mirrors Git's textual commit:
//!
//! ```text
//! tree <hex>\n
//! parent <hex>\n    (zero or more)
//! author <name> <<email>> <unix_secs> +0000\n
//! committer <name> <<email>> <unix_secs> +0000\n
//! gpgsig <first signature line>\n        (optional, Phase 7)
//!  <continuation line>\n                 (zero or more, leading space)
//! \n
//! <message>\n
//! ```
//!
//! The `gpgsig` header uses Git's multi-line header convention: the
//! first line follows `gpgsig ` and subsequent lines start with a single
//! space. The header sits between `committer` and the blank line that
//! separates headers from the message.

use std::fmt::Write as _;

use crate::error::TenzenError;
use crate::hash::ObjectId;

/// Author/committer block: identity plus a wall-clock timestamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitAuthor {
    /// Display name (e.g. `"Alice"`).
    pub name: String,
    /// Email address without the angle brackets (e.g. `"alice@example.com"`).
    pub email: String,
    /// Seconds since the Unix epoch.
    pub unix_seconds: i64,
    /// Timezone offset in minutes from UTC. Phase 1 hard-codes `0`.
    pub tz_offset_minutes: i32,
}

impl CommitAuthor {
    fn encode_into(&self, out: &mut String) {
        let _ = write!(
            out,
            "{} <{}> {} {}",
            self.name,
            self.email,
            self.unix_seconds,
            format_offset(self.tz_offset_minutes)
        );
    }

    fn parse(line: &str) -> Result<Self, TenzenError> {
        // Expected shape: `Name Maybe Multi-word <email> <seconds> <+HHMM>`.
        let lt = line.find('<').ok_or_else(|| TenzenError::InvalidObject {
            context: "commit author".to_string(),
            reason: "missing '<' before email".to_string(),
        })?;
        let gt = line[lt..]
            .find('>')
            .ok_or_else(|| TenzenError::InvalidObject {
                context: "commit author".to_string(),
                reason: "missing '>' after email".to_string(),
            })?
            + lt;
        let name = line[..lt].trim_end().to_string();
        let email = line[lt + 1..gt].to_string();
        let tail = line[gt + 1..].trim();
        let mut parts = tail.split_whitespace();
        let secs_str = parts.next().ok_or_else(|| TenzenError::InvalidObject {
            context: "commit author".to_string(),
            reason: "missing timestamp".to_string(),
        })?;
        let offset_str = parts.next().ok_or_else(|| TenzenError::InvalidObject {
            context: "commit author".to_string(),
            reason: "missing timezone offset".to_string(),
        })?;
        let unix_seconds: i64 = secs_str.parse().map_err(|_| TenzenError::InvalidObject {
            context: "commit author".to_string(),
            reason: format!("timestamp {secs_str:?} is not an integer"),
        })?;
        let tz_offset_minutes = parse_offset(offset_str)?;
        Ok(Self {
            name,
            email,
            unix_seconds,
            tz_offset_minutes,
        })
    }
}

fn format_offset(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let abs = minutes.unsigned_abs();
    let hours = abs / 60;
    let mins = abs % 60;
    format!("{sign}{hours:02}{mins:02}")
}

fn parse_offset(s: &str) -> Result<i32, TenzenError> {
    if s.len() != 5 {
        return Err(TenzenError::InvalidObject {
            context: "commit author".to_string(),
            reason: format!("bad timezone offset {s:?}"),
        });
    }
    let bytes = s.as_bytes();
    let sign: i32 = match bytes[0] {
        b'+' => 1,
        b'-' => -1,
        _ => {
            return Err(TenzenError::InvalidObject {
                context: "commit author".to_string(),
                reason: format!("bad timezone sign in {s:?}"),
            });
        }
    };
    let hours: i32 = std::str::from_utf8(&bytes[1..3])
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| TenzenError::InvalidObject {
            context: "commit author".to_string(),
            reason: format!("bad timezone hours in {s:?}"),
        })?;
    let minutes: i32 = std::str::from_utf8(&bytes[3..5])
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| TenzenError::InvalidObject {
            context: "commit author".to_string(),
            reason: format!("bad timezone minutes in {s:?}"),
        })?;
    Ok(sign * (hours * 60 + minutes))
}

/// A commit object — root tree plus zero-or-more parents plus authorship
/// metadata and a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// OID of the root tree this commit points at.
    pub tree: ObjectId,
    /// Parent commit OIDs. Empty for an initial commit; one for a regular
    /// commit; two or more for a merge.
    pub parents: Vec<ObjectId>,
    /// Author block — who wrote the change.
    pub author: CommitAuthor,
    /// Committer block — who recorded the commit. Often identical to author.
    pub committer: CommitAuthor,
    /// Optional commit signature — the full PEM-armored block (e.g.
    /// `-----BEGIN SSH SIGNATURE-----…-----END SSH SIGNATURE-----`).
    /// Encoded as a `gpgsig` multi-line header before the message blank
    /// line, matching Git's wire format. Phase 7 produces these via SSH;
    /// other backends may produce equivalent envelopes later.
    pub signature: Option<String>,
    /// Optional Jujutsu-style **change identity** that survives across
    /// rewrites. Encoded as a `change-id <hex>` header before the
    /// `gpgsig` block. Git ignores unknown headers, so commits with a
    /// `change-id` remain compatible with vanilla Git tooling.
    ///
    /// Generated once per commit (fresh for initial commits, inherited
    /// from the first parent for regular commits), and preserved by
    /// `--amend` and the rebase engine so descendants can be tracked
    /// across history rewrites.
    pub change_id: Option<ObjectId>,
    /// Commit message. A trailing newline is added on encode if missing.
    pub message: String,
}

impl Commit {
    /// Encodes the commit body — `<header lines>\n\n<message>\n`.
    pub fn encode_body(&self) -> Vec<u8> {
        let mut out = String::new();
        let _ = writeln!(out, "tree {}", self.tree);
        for parent in &self.parents {
            let _ = writeln!(out, "parent {parent}");
        }
        out.push_str("author ");
        self.author.encode_into(&mut out);
        out.push('\n');
        out.push_str("committer ");
        self.committer.encode_into(&mut out);
        out.push('\n');
        if let Some(change_id) = &self.change_id {
            let _ = writeln!(out, "change-id {change_id}");
        }
        if let Some(sig) = &self.signature {
            let mut lines = sig.lines();
            if let Some(first) = lines.next() {
                out.push_str("gpgsig ");
                out.push_str(first);
                out.push('\n');
                for line in lines {
                    out.push(' ');
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
        out.push('\n');
        out.push_str(&self.message);
        if !self.message.ends_with('\n') {
            out.push('\n');
        }
        out.into_bytes()
    }

    /// Returns the byte sequence the signer signs over — the same shape
    /// as [`encode_body`](Self::encode_body) but with the signature
    /// header omitted. Used by `Repository::commit` to compute a stable
    /// payload independent of the final signature bytes.
    pub fn payload_for_signing(&self) -> Vec<u8> {
        let mut bare = self.clone();
        bare.signature = None;
        bare.encode_body()
    }

    /// Decodes the commit body back into a [`Commit`].
    pub fn decode_body(bytes: &[u8]) -> Result<Self, TenzenError> {
        let text = std::str::from_utf8(bytes).map_err(|_| TenzenError::InvalidObject {
            context: "commit body".to_string(),
            reason: "commit body is not valid UTF-8".to_string(),
        })?;

        let mut tree: Option<ObjectId> = None;
        let mut parents = Vec::new();
        let mut author: Option<CommitAuthor> = None;
        let mut committer: Option<CommitAuthor> = None;
        let mut signature: Option<String> = None;
        let mut change_id: Option<ObjectId> = None;

        let blank = text
            .find("\n\n")
            .ok_or_else(|| TenzenError::InvalidObject {
                context: "commit body".to_string(),
                reason: "missing blank line before message".to_string(),
            })?;
        let header = &text[..blank];
        let message = text[blank + 2..].to_string();

        let lines: Vec<&str> = header.split('\n').collect();
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            if let Some(rest) = line.strip_prefix("tree ") {
                tree = Some(ObjectId::from_hex(rest)?);
            } else if let Some(rest) = line.strip_prefix("parent ") {
                parents.push(ObjectId::from_hex(rest)?);
            } else if let Some(rest) = line.strip_prefix("author ") {
                author = Some(CommitAuthor::parse(rest)?);
            } else if let Some(rest) = line.strip_prefix("committer ") {
                committer = Some(CommitAuthor::parse(rest)?);
            } else if let Some(rest) = line.strip_prefix("change-id ") {
                change_id = Some(ObjectId::from_hex(rest)?);
            } else if let Some(rest) = line.strip_prefix("gpgsig ") {
                let mut acc = String::from(rest);
                while i + 1 < lines.len() && lines[i + 1].starts_with(' ') {
                    acc.push('\n');
                    acc.push_str(&lines[i + 1][1..]);
                    i += 1;
                }
                signature = Some(acc);
            } else if line.is_empty() {
                // pre-message blank line guard — ignored
            } else {
                return Err(TenzenError::InvalidObject {
                    context: "commit body".to_string(),
                    reason: format!("unknown header {line:?}"),
                });
            }
            i += 1;
        }

        Ok(Self {
            tree: tree.ok_or_else(|| TenzenError::InvalidObject {
                context: "commit body".to_string(),
                reason: "missing tree".to_string(),
            })?,
            parents,
            author: author.ok_or_else(|| TenzenError::InvalidObject {
                context: "commit body".to_string(),
                reason: "missing author".to_string(),
            })?,
            committer: committer.ok_or_else(|| TenzenError::InvalidObject {
                context: "commit body".to_string(),
                reason: "missing committer".to_string(),
            })?,
            signature,
            change_id,
            message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_author() -> CommitAuthor {
        CommitAuthor {
            name: "Alice".to_string(),
            email: "alice@example.com".to_string(),
            unix_seconds: 1_700_000_000,
            tz_offset_minutes: 0,
        }
    }

    #[test]
    fn round_trip_commit() {
        let commit = Commit {
            tree: ObjectId::from_bytes([1u8; 32]),
            parents: vec![ObjectId::from_bytes([2u8; 32])],
            author: fake_author(),
            committer: fake_author(),
            signature: None,
            change_id: None,
            message: "initial commit\n".to_string(),
        };
        let encoded = commit.encode_body();
        let decoded = Commit::decode_body(&encoded).unwrap();
        assert_eq!(decoded, commit);
    }

    #[test]
    fn message_without_trailing_newline_is_normalised() {
        let commit = Commit {
            tree: ObjectId::from_bytes([0u8; 32]),
            parents: vec![],
            author: fake_author(),
            committer: fake_author(),
            signature: None,
            change_id: None,
            message: "msg".to_string(),
        };
        let encoded = commit.encode_body();
        assert!(encoded.ends_with(b"msg\n"));
        let decoded = Commit::decode_body(&encoded).unwrap();
        assert_eq!(decoded.message, "msg\n");
    }

    #[test]
    fn rejects_missing_tree_header() {
        let body = b"author Alice <a@b> 1 +0000\ncommitter Alice <a@b> 1 +0000\n\nhi\n";
        let err = Commit::decode_body(body).unwrap_err();
        assert!(err.to_string().contains("missing tree"));
    }

    #[test]
    fn tz_offset_round_trip_negative() {
        let mut author = fake_author();
        author.tz_offset_minutes = -300; // -0500
        let commit = Commit {
            tree: ObjectId::from_bytes([0u8; 32]),
            parents: vec![],
            author: author.clone(),
            committer: author,
            signature: None,
            change_id: None,
            message: "tz\n".to_string(),
        };
        let bytes = commit.encode_body();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("-0500"), "got: {text}");
        let decoded = Commit::decode_body(&bytes).unwrap();
        assert_eq!(decoded.author.tz_offset_minutes, -300);
    }

    #[test]
    fn round_trip_commit_with_signature() {
        let sig = "-----BEGIN SSH SIGNATURE-----\n\
                   AAAAB3NzaC1lZDI1NTE5AAAAIGFrZS1zaWctZGF0YQAAAA==\n\
                   -----END SSH SIGNATURE-----";
        let commit = Commit {
            tree: ObjectId::from_bytes([1u8; 32]),
            parents: vec![],
            author: fake_author(),
            committer: fake_author(),
            signature: Some(sig.to_string()),
            change_id: None,
            message: "signed\n".to_string(),
        };
        let bytes = commit.encode_body();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("\ngpgsig -----BEGIN SSH SIGNATURE-----\n"));
        assert!(text.contains("\n -----END SSH SIGNATURE-----\n"));
        let decoded = Commit::decode_body(&bytes).unwrap();
        assert_eq!(decoded, commit);
    }

    #[test]
    fn payload_for_signing_omits_gpgsig() {
        let sig = "-----BEGIN SSH SIGNATURE-----\nAAAA\n-----END SSH SIGNATURE-----";
        let unsigned = Commit {
            tree: ObjectId::from_bytes([1u8; 32]),
            parents: vec![],
            author: fake_author(),
            committer: fake_author(),
            signature: None,
            change_id: None,
            message: "hi\n".to_string(),
        };
        let signed = Commit {
            signature: Some(sig.to_string()),
            change_id: None,
            ..unsigned.clone()
        };
        assert_eq!(unsigned.encode_body(), signed.payload_for_signing());
    }

    #[test]
    fn rejects_unknown_header_without_gpgsig_match() {
        // Header line that doesn't start with a known prefix and is not a
        // gpgsig continuation should still error.
        let body = b"tree 0000000000000000000000000000000000000000000000000000000000000000\n\
                     author A <a@b> 1 +0000\n\
                     committer A <a@b> 1 +0000\n\
                     bogus header\n\nhi\n";
        let err = Commit::decode_body(body).unwrap_err();
        assert!(err.to_string().contains("unknown header"));
    }
}
