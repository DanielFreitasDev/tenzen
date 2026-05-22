//! Word-level diff helper used by the diff viewer to highlight which
//! tokens changed between paired `Add`/`Remove` lines.

use similar::{Algorithm, ChangeTag, TextDiff};

/// One word-sized chunk of a paired-line diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WordPiece {
    /// Word present on both sides.
    Common(String),
    /// Word that appears on the new (`+`) side only.
    Added(String),
    /// Word that appears on the old (`-`) side only.
    Removed(String),
}

/// Returns the word-level diff of `old` vs `new`. Words are split by
/// the `similar` crate's default tokenizer (whitespace + punctuation).
pub(crate) fn word_diff(old: &str, new: &str) -> Vec<WordPiece> {
    let d = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .diff_words(old, new);
    d.iter_all_changes()
        .map(|c| {
            let text = c.value().to_string();
            match c.tag() {
                ChangeTag::Equal => WordPiece::Common(text),
                ChangeTag::Insert => WordPiece::Added(text),
                ChangeTag::Delete => WordPiece::Removed(text),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_yields_only_common() {
        let out = word_diff("hello world", "hello world");
        assert!(out.iter().all(|p| matches!(p, WordPiece::Common(_))));
    }

    #[test]
    fn changed_word_isolated() {
        let out = word_diff("hello world", "hello there");
        assert!(out
            .iter()
            .any(|p| matches!(p, WordPiece::Removed(s) if s == "world")));
        assert!(out
            .iter()
            .any(|p| matches!(p, WordPiece::Added(s) if s == "there")));
        assert!(out
            .iter()
            .any(|p| matches!(p, WordPiece::Common(s) if s == "hello")));
    }
}
