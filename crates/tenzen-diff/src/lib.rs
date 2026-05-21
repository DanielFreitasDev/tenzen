//! `tenzen-diff` — text-diff engine producing structured hunks.
//!
//! The crate exposes two layers:
//!
//! * [`diff_text`] computes a [`DiffOutput`] containing `Vec<Hunk>` (or
//!   detects that the inputs are binary or byte-identical). Tools that
//!   want machine-readable output (TUI, JSON renderer) consume this
//!   directly.
//! * [`format_unified`] turns a [`DiffOutput`] into the classic
//!   `--- /+++ /@@` unified-diff text — what the CLI prints.
//!
//! The underlying algorithm is `imara_diff`'s Histogram diff, which Git
//! itself uses as `diff.algorithm=histogram`.
//!
//! ## CRLF / LF
//!
//! Phase 2 does not normalise line endings. Lines are tokenised on `\n`,
//! so `foo\r\n` and `foo\n` are treated as distinct lines. The trailing
//! `\r` is preserved verbatim in the rendered output.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::ops::Range;

use imara_diff::intern::InternedInput;
use imara_diff::sources::byte_lines_with_terminator;
use imara_diff::{diff, Algorithm, Sink};

pub use tenzen_core::TenzenError as Error;

/// Returns the `tenzen-diff` crate's semantic version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Outcome of [`diff_text`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffOutput {
    /// Both sides are text. Carries the hunks plus a flag for each side
    /// indicating whether it ends in a newline. Renderers use the flag
    /// to emit the `\ No newline at end of file` marker.
    Text {
        /// The diff hunks, in order.
        hunks: Vec<Hunk>,
        /// `true` when the "old" side's last line ends with `\n`.
        old_has_trailing_newline: bool,
        /// `true` when the "new" side's last line ends with `\n`.
        new_has_trailing_newline: bool,
    },
    /// At least one side is binary (contains a `NUL`).
    Binary,
    /// The two byte slices are identical.
    Identical,
}

/// A single contiguous block of `Context`/`Add`/`Remove` lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// 1-based start line on the old side.
    pub old_start: usize,
    /// Number of old-side lines covered by the hunk (context + removed).
    pub old_lines: usize,
    /// 1-based start line on the new side.
    pub new_start: usize,
    /// Number of new-side lines covered by the hunk (context + added).
    pub new_lines: usize,
    /// Lines that make up the hunk.
    pub lines: Vec<HunkLine>,
}

/// One line inside a [`Hunk`].
///
/// The string is stored without a trailing `\n` — the renderer adds one
/// when emitting unified-diff text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HunkLine {
    /// Line present on both sides.
    Context(String),
    /// Line on the new side only.
    Add(String),
    /// Line on the old side only.
    Remove(String),
}

/// Computes a structured diff between two byte slices.
///
/// `context_lines` controls how many surrounding context lines each
/// hunk carries (Git default is `3`).
#[must_use]
pub fn diff_text(old_bytes: &[u8], new_bytes: &[u8], context_lines: usize) -> DiffOutput {
    if old_bytes == new_bytes {
        return DiffOutput::Identical;
    }
    if contains_nul(old_bytes) || contains_nul(new_bytes) {
        return DiffOutput::Binary;
    }

    let old_has_trailing_newline = ends_with_newline(old_bytes);
    let new_has_trailing_newline = ends_with_newline(new_bytes);

    let input = InternedInput::new(
        byte_lines_with_terminator(old_bytes),
        byte_lines_with_terminator(new_bytes),
    );

    let before_lines: Vec<String> = input
        .before
        .iter()
        .map(|&token| line_to_string(input.interner[token]))
        .collect();
    let after_lines: Vec<String> = input
        .after
        .iter()
        .map(|&token| line_to_string(input.interner[token]))
        .collect();

    let builder = HunkBuilder::new(&before_lines, &after_lines, context_lines);
    let hunks = diff(Algorithm::Histogram, &input, builder);

    DiffOutput::Text {
        hunks,
        old_has_trailing_newline,
        new_has_trailing_newline,
    }
}

/// Renders a [`DiffOutput`] in the unified-diff text format.
///
/// `old_label` / `new_label` are the per-side display labels (e.g. file
/// paths). For binary content, the function returns a one-line stub
/// equivalent to Git's `Binary files ... differ` message. For identical
/// content it returns an empty string.
#[must_use]
pub fn format_unified(out: &DiffOutput, old_label: &str, new_label: &str) -> String {
    match out {
        DiffOutput::Identical => String::new(),
        DiffOutput::Binary => {
            format!("Binary files a/{old_label} and b/{new_label} differ\n")
        }
        DiffOutput::Text {
            hunks,
            old_has_trailing_newline,
            new_has_trailing_newline,
        } => render_unified(
            hunks,
            old_label,
            new_label,
            *old_has_trailing_newline,
            *new_has_trailing_newline,
        ),
    }
}

fn render_unified(
    hunks: &[Hunk],
    old_label: &str,
    new_label: &str,
    old_has_trailing_newline: bool,
    new_has_trailing_newline: bool,
) -> String {
    let mut out = String::new();
    out.push_str("--- a/");
    out.push_str(old_label);
    out.push('\n');
    out.push_str("+++ b/");
    out.push_str(new_label);
    out.push('\n');
    let last = hunks.len().saturating_sub(1);
    for (idx, hunk) in hunks.iter().enumerate() {
        let _ = writeln!(
            out,
            "@@ -{},{} +{},{} @@",
            hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
        );
        let last_line = hunk.lines.len().saturating_sub(1);
        for (line_idx, line) in hunk.lines.iter().enumerate() {
            let is_last_overall = idx == last && line_idx == last_line;
            match line {
                HunkLine::Context(text) => {
                    out.push(' ');
                    out.push_str(text);
                    out.push('\n');
                    if is_last_overall && !old_has_trailing_newline && !new_has_trailing_newline {
                        out.push_str("\\ No newline at end of file\n");
                    }
                }
                HunkLine::Add(text) => {
                    out.push('+');
                    out.push_str(text);
                    out.push('\n');
                    if is_last_overall && !new_has_trailing_newline {
                        out.push_str("\\ No newline at end of file\n");
                    }
                }
                HunkLine::Remove(text) => {
                    out.push('-');
                    out.push_str(text);
                    out.push('\n');
                    if is_last_overall && !old_has_trailing_newline {
                        out.push_str("\\ No newline at end of file\n");
                    }
                }
            }
        }
    }
    out
}

fn line_to_string(line: &[u8]) -> String {
    // Strip the trailing newline (and CR-LF) so the renderer can append
    // exactly one `\n` itself.
    let mut end = line.len();
    if end > 0 && line[end - 1] == b'\n' {
        end -= 1;
        if end > 0 && line[end - 1] == b'\r' {
            end -= 1;
        }
    }
    // The diff is line-based; if a line is not valid UTF-8 we still want
    // to render something readable, so fall back to lossy conversion.
    String::from_utf8_lossy(&line[..end]).into_owned()
}

fn contains_nul(bytes: &[u8]) -> bool {
    bytes.contains(&0)
}

fn ends_with_newline(bytes: &[u8]) -> bool {
    bytes.last().copied() == Some(b'\n')
}

/// Sink that turns `imara-diff`'s edit script into [`Hunk`] structs.
struct HunkBuilder<'a> {
    before: &'a [String],
    after: &'a [String],
    context_lines: usize,

    hunks: Vec<Hunk>,
    pending: Option<Hunk>,
    cursor: u32,
}

impl<'a> HunkBuilder<'a> {
    fn new(before: &'a [String], after: &'a [String], context_lines: usize) -> Self {
        Self {
            before,
            after,
            context_lines,
            hunks: Vec::new(),
            pending: None,
            cursor: 0,
        }
    }

    fn ensure_hunk(&mut self, before_start: u32, after_start: u32, context_back: u32) -> &mut Hunk {
        if self.pending.is_none() {
            let leading = context_back as usize;
            let before_origin = before_start.saturating_sub(context_back);
            let after_origin = after_start.saturating_sub(context_back);
            let mut lines = Vec::with_capacity(leading);
            for i in 0..leading {
                let idx = before_origin as usize + i;
                lines.push(HunkLine::Context(self.before[idx].clone()));
            }
            self.pending = Some(Hunk {
                old_start: (before_origin + 1) as usize,
                old_lines: leading,
                new_start: (after_origin + 1) as usize,
                new_lines: leading,
                lines,
            });
        }
        self.pending.as_mut().expect("hunk just created")
    }

    fn flush(&mut self) {
        if let Some(hunk) = self.pending.take() {
            self.hunks.push(hunk);
        }
    }
}

impl Sink for HunkBuilder<'_> {
    type Out = Vec<Hunk>;

    fn process_change(&mut self, before: Range<u32>, after: Range<u32>) {
        // How far is this change from the cursor?
        let gap = before.start - self.cursor;
        let context = u32::try_from(self.context_lines).unwrap_or(u32::MAX);

        if let Some(_existing) = self.pending.as_ref() {
            if gap > context * 2 {
                // The two changes are too far apart — flush the trailing
                // context of the current hunk and start a new one.
                let trailing = context.min(gap);
                let hunk = self.pending.as_mut().expect("pending");
                for i in 0..trailing {
                    let idx = (self.cursor + i) as usize;
                    hunk.lines.push(HunkLine::Context(self.before[idx].clone()));
                }
                hunk.old_lines += trailing as usize;
                hunk.new_lines += trailing as usize;
                self.flush();
            } else {
                // Merge: emit the gap as context inside the existing hunk.
                let hunk = self.pending.as_mut().expect("pending");
                for i in 0..gap {
                    let idx = (self.cursor + i) as usize;
                    hunk.lines.push(HunkLine::Context(self.before[idx].clone()));
                }
                hunk.old_lines += gap as usize;
                hunk.new_lines += gap as usize;
            }
        }

        let context_back = if self.pending.is_some() {
            0
        } else {
            context.min(before.start)
        };

        // Make sure a hunk is open.
        let _ = self.ensure_hunk(before.start, after.start, context_back);

        // Record removals and additions.
        let removed = (before.end - before.start) as usize;
        let added = (after.end - after.start) as usize;
        let hunk = self.pending.as_mut().expect("hunk open");
        for i in before.start..before.end {
            hunk.lines
                .push(HunkLine::Remove(self.before[i as usize].clone()));
        }
        for i in after.start..after.end {
            hunk.lines
                .push(HunkLine::Add(self.after[i as usize].clone()));
        }
        hunk.old_lines += removed;
        hunk.new_lines += added;

        self.cursor = before.end;
    }

    fn finish(mut self) -> Self::Out {
        // Append trailing context to the last open hunk, if any.
        if let Some(hunk) = self.pending.as_mut() {
            let total = u32::try_from(self.before.len()).unwrap_or(u32::MAX);
            let remaining = total.saturating_sub(self.cursor);
            let trailing = u32::try_from(self.context_lines)
                .unwrap_or(u32::MAX)
                .min(remaining);
            for i in 0..trailing {
                let idx = (self.cursor + i) as usize;
                hunk.lines.push(HunkLine::Context(self.before[idx].clone()));
            }
            hunk.old_lines += trailing as usize;
            hunk.new_lines += trailing as usize;
        }
        self.flush();
        self.hunks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_non_empty() {
        assert!(!version().is_empty());
    }

    #[test]
    fn identical_bytes_return_identical() {
        let out = diff_text(b"hello\n", b"hello\n", 3);
        assert_eq!(out, DiffOutput::Identical);
    }

    #[test]
    fn nul_byte_in_either_side_returns_binary() {
        let out = diff_text(b"foo\0bar", b"foo\0baz", 3);
        assert_eq!(out, DiffOutput::Binary);
        let out2 = diff_text(b"plain\n", b"foo\0bar", 3);
        assert_eq!(out2, DiffOutput::Binary);
    }

    #[test]
    fn pure_addition_yields_add_hunk() {
        let out = diff_text(b"", b"hello\n", 3);
        match out {
            DiffOutput::Text { hunks, .. } => {
                assert_eq!(hunks.len(), 1);
                let h = &hunks[0];
                assert_eq!(h.old_lines, 0);
                assert_eq!(h.new_lines, 1);
                assert!(matches!(&h.lines[0], HunkLine::Add(s) if s == "hello"));
            }
            _ => panic!("expected text diff, got {out:?}"),
        }
    }

    #[test]
    fn pure_deletion_yields_remove_hunk() {
        let out = diff_text(b"hello\n", b"", 3);
        match out {
            DiffOutput::Text { hunks, .. } => {
                assert_eq!(hunks.len(), 1);
                let h = &hunks[0];
                assert_eq!(h.old_lines, 1);
                assert_eq!(h.new_lines, 0);
                assert!(matches!(&h.lines[0], HunkLine::Remove(s) if s == "hello"));
            }
            _ => panic!("expected text diff"),
        }
    }

    #[test]
    fn middle_modification_has_context_around_change() {
        let old = b"a\nb\nc\nd\ne\n";
        let new = b"a\nb\nC\nd\ne\n";
        let out = diff_text(old, new, 3);
        match out {
            DiffOutput::Text { hunks, .. } => {
                assert_eq!(hunks.len(), 1);
                let h = &hunks[0];
                // Expect: context a, b, remove c, add C, context d, e.
                let strs: Vec<&HunkLine> = h.lines.iter().collect();
                assert!(matches!(strs[0], HunkLine::Context(s) if s == "a"));
                assert!(matches!(strs[1], HunkLine::Context(s) if s == "b"));
                assert!(matches!(strs[2], HunkLine::Remove(s) if s == "c"));
                assert!(matches!(strs[3], HunkLine::Add(s) if s == "C"));
                assert!(matches!(strs[4], HunkLine::Context(s) if s == "d"));
                assert!(matches!(strs[5], HunkLine::Context(s) if s == "e"));
            }
            _ => panic!("expected text diff"),
        }
    }

    #[test]
    fn format_unified_emits_headers_and_hunk() {
        let old = b"a\nb\n";
        let new = b"a\nB\n";
        let out = diff_text(old, new, 3);
        let text = format_unified(&out, "foo.txt", "foo.txt");
        assert!(text.starts_with("--- a/foo.txt\n+++ b/foo.txt\n@@ "));
        assert!(text.contains("\n-b\n+B\n"));
    }

    #[test]
    fn format_unified_emits_no_newline_marker() {
        let old = b"hello\n";
        let new = b"hello";
        let out = diff_text(old, new, 3);
        let text = format_unified(&out, "x", "x");
        assert!(
            text.contains("\\ No newline at end of file"),
            "expected marker in: {text}"
        );
    }

    #[test]
    fn binary_format_emits_stub_message() {
        let out = DiffOutput::Binary;
        let text = format_unified(&out, "a.bin", "a.bin");
        assert!(text.contains("Binary files"));
    }

    #[test]
    fn identical_format_returns_empty_string() {
        let out = DiffOutput::Identical;
        assert_eq!(format_unified(&out, "x", "x"), "");
    }
}
