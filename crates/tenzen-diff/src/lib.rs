//! `tenzen-diff` — text-diff and three-way-merge engine.
//!
//! The crate exposes three layers:
//!
//! * [`diff_text`] computes a [`DiffOutput`] containing `Vec<Hunk>` (or
//!   detects that the inputs are binary or byte-identical). Tools that
//!   want machine-readable output (TUI, JSON renderer) consume this
//!   directly.
//! * [`format_unified`] turns a [`DiffOutput`] into the classic
//!   `--- /+++ /@@` unified-diff text — what the CLI prints.
//! * [`three_way_merge`] performs a line-based diff3 merge of two sides
//!   against a common ancestor, emitting either clean bytes or bytes
//!   with diff3-style conflict markers plus a [`ConflictHunk`] list.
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

// =====================================================================
// Three-way merge (diff3)
// =====================================================================

/// Labels embedded inside diff3 conflict markers.
///
/// Each side carries a short label (typically a branch name or `HEAD`)
/// so the resulting marker text identifies which version is which.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeLabels {
    /// Label for the "base" side (the common ancestor block in diff3).
    pub base: String,
    /// Label for our side — typically `HEAD` or the current branch name.
    pub ours: String,
    /// Label for their side — typically the branch being merged.
    pub theirs: String,
}

impl MergeLabels {
    /// Convenience constructor.
    pub fn new(
        base: impl Into<String>,
        ours: impl Into<String>,
        theirs: impl Into<String>,
    ) -> Self {
        Self {
            base: base.into(),
            ours: ours.into(),
            theirs: theirs.into(),
        }
    }
}

/// Outcome of [`three_way_merge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    /// The merge produced unambiguous output. `bytes` holds the merged
    /// content.
    Clean {
        /// Merged bytes ready to write to disk.
        bytes: Vec<u8>,
    },
    /// The merge produced output with one or more unresolved conflicts.
    /// For text inputs, `bytes` carries the result with diff3-style
    /// conflict markers; for binary, `bytes` carries the "ours" side and
    /// `hunks` is empty.
    Conflicted {
        /// Merged bytes (with markers for text inputs).
        bytes: Vec<u8>,
        /// Per-conflict descriptors.
        hunks: Vec<ConflictHunk>,
        /// Whether the conflict was detected on text or binary inputs.
        kind: ConflictKind,
    },
}

/// Whether a [`MergeOutcome::Conflicted`] involves text or binary content.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    /// Both sides are text; markers embedded in `bytes`.
    Text,
    /// At least one side is binary (contained a NUL byte); no markers
    /// possible.
    Binary,
}

/// One conflicting region in 1-based line coordinates.
///
/// Ranges are 1-based with an exclusive end (`base_range.start == 4,
/// end == 6` means "base lines 4 and 5"). An empty range
/// (`start == end`) is meaningful — it represents an insertion point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictHunk {
    /// Range of base lines (1-based, exclusive end).
    pub base_range: Range<usize>,
    /// Range of ours lines (1-based, exclusive end).
    pub ours_range: Range<usize>,
    /// Range of theirs lines (1-based, exclusive end).
    pub theirs_range: Range<usize>,
}

/// Computes a three-way line-based merge of `ours` and `theirs` against
/// the common ancestor `base`.
///
/// Fast paths short-circuit when any pair of sides is byte-identical;
/// otherwise the function detects binary inputs (NUL byte) and falls
/// back to a diff3 merge for text. Conflicts are emitted with diff3
/// markers (`<<<<<<<` / `|||||||` / `=======` / `>>>>>>>`), and the
/// returned [`ConflictHunk`] list mirrors each marker's line ranges.
#[must_use]
pub fn three_way_merge(
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
    labels: &MergeLabels,
) -> MergeOutcome {
    // Fast paths — apply to both text and binary inputs.
    if ours == theirs {
        return MergeOutcome::Clean {
            bytes: ours.to_vec(),
        };
    }
    if ours == base {
        return MergeOutcome::Clean {
            bytes: theirs.to_vec(),
        };
    }
    if theirs == base {
        return MergeOutcome::Clean {
            bytes: ours.to_vec(),
        };
    }
    // Binary: no markers possible. Surface "ours" as the working content.
    if contains_nul(base) || contains_nul(ours) || contains_nul(theirs) {
        return MergeOutcome::Conflicted {
            bytes: ours.to_vec(),
            hunks: Vec::new(),
            kind: ConflictKind::Binary,
        };
    }
    diff3_merge_text(base, ours, theirs, labels)
}

#[derive(Default)]
struct EditCollector {
    edits: Vec<(Range<u32>, Range<u32>)>,
}

impl Sink for EditCollector {
    type Out = Vec<(Range<u32>, Range<u32>)>;

    fn process_change(&mut self, before: Range<u32>, after: Range<u32>) {
        self.edits.push((before, after));
    }

    fn finish(self) -> Self::Out {
        self.edits
    }
}

fn diff3_merge_text(base: &[u8], ours: &[u8], theirs: &[u8], labels: &MergeLabels) -> MergeOutcome {
    let input_o = InternedInput::new(
        byte_lines_with_terminator(base),
        byte_lines_with_terminator(ours),
    );
    let edits_o = diff(Algorithm::Histogram, &input_o, EditCollector::default());

    let input_t = InternedInput::new(
        byte_lines_with_terminator(base),
        byte_lines_with_terminator(theirs),
    );
    let edits_t = diff(Algorithm::Histogram, &input_t, EditCollector::default());

    // Lines are stored as &[u8] inside each interner. The two interners
    // store the same base content; we use `base_lines_o` for both base
    // line lookups.
    let base_lines: Vec<&[u8]> = input_o
        .before
        .iter()
        .map(|&tok| input_o.interner[tok])
        .collect();
    let ours_lines: Vec<&[u8]> = input_o
        .after
        .iter()
        .map(|&tok| input_o.interner[tok])
        .collect();
    let theirs_lines: Vec<&[u8]> = input_t
        .after
        .iter()
        .map(|&tok| input_t.interner[tok])
        .collect();

    let base_len = base_lines.len();
    let ours_len = ours_lines.len();
    let theirs_len = theirs_lines.len();

    // Complement of edits = matched intervals.
    let matched_o = matched_intervals(&edits_o, base_len, ours_len);
    let matched_t = matched_intervals(&edits_t, base_len, theirs_len);

    // Common matches: a base position `bi` is "common" if it belongs to
    // a matched interval on each side. We record (bi, oi, ti).
    let mut common: Vec<(usize, usize, usize)> = Vec::new();
    let mut oi_cursor = 0usize;
    let mut ti_cursor = 0usize;
    for bi in 0..base_len {
        while oi_cursor < matched_o.len() && matched_o[oi_cursor].0.end <= bi {
            oi_cursor += 1;
        }
        while ti_cursor < matched_t.len() && matched_t[ti_cursor].0.end <= bi {
            ti_cursor += 1;
        }
        let in_o = oi_cursor < matched_o.len() && matched_o[oi_cursor].0.contains(&bi);
        let in_t = ti_cursor < matched_t.len() && matched_t[ti_cursor].0.contains(&bi);
        if in_o && in_t {
            let (br_o, sr_o) = &matched_o[oi_cursor];
            let oi = sr_o.start + (bi - br_o.start);
            let (br_t, sr_t) = &matched_t[ti_cursor];
            let ti = sr_t.start + (bi - br_t.start);
            common.push((bi, oi, ti));
        }
    }

    // Walk: alternate "unstable chunk" between consecutive common
    // matches with "stable line" at each common match.
    let mut bytes: Vec<u8> = Vec::with_capacity(base.len().max(ours.len()).max(theirs.len()));
    let mut hunks: Vec<ConflictHunk> = Vec::new();

    let mut bi_cur = 0usize;
    let mut oi_cur = 0usize;
    let mut ti_cur = 0usize;

    for &(bi, oi, ti) in &common {
        if bi_cur < bi || oi_cur < oi || ti_cur < ti {
            resolve_chunk(
                &base_lines[bi_cur..bi],
                &ours_lines[oi_cur..oi],
                &theirs_lines[ti_cur..ti],
                bi_cur + 1..bi + 1,
                oi_cur + 1..oi + 1,
                ti_cur + 1..ti + 1,
                labels,
                &mut bytes,
                &mut hunks,
            );
        }
        bytes.extend_from_slice(base_lines[bi]);
        bi_cur = bi + 1;
        oi_cur = oi + 1;
        ti_cur = ti + 1;
    }
    // Tail chunk after the last common match (or the whole content if
    // there were no common matches at all).
    if bi_cur < base_len || oi_cur < ours_len || ti_cur < theirs_len {
        resolve_chunk(
            &base_lines[bi_cur..base_len],
            &ours_lines[oi_cur..ours_len],
            &theirs_lines[ti_cur..theirs_len],
            bi_cur + 1..base_len + 1,
            oi_cur + 1..ours_len + 1,
            ti_cur + 1..theirs_len + 1,
            labels,
            &mut bytes,
            &mut hunks,
        );
    }

    if hunks.is_empty() {
        MergeOutcome::Clean { bytes }
    } else {
        MergeOutcome::Conflicted {
            bytes,
            hunks,
            kind: ConflictKind::Text,
        }
    }
}

fn matched_intervals(
    edits: &[(Range<u32>, Range<u32>)],
    base_len: usize,
    side_len: usize,
) -> Vec<(Range<usize>, Range<usize>)> {
    let mut out = Vec::with_capacity(edits.len() + 1);
    let mut bi = 0usize;
    let mut si = 0usize;
    for (br, sr) in edits {
        let br_start = br.start as usize;
        let br_end = br.end as usize;
        let sr_end = sr.end as usize;
        if br_start > bi {
            let len = br_start - bi;
            out.push((bi..br_start, si..si + len));
        }
        bi = br_end;
        si = sr_end;
    }
    if bi < base_len {
        out.push((bi..base_len, si..side_len));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn resolve_chunk(
    base_chunk: &[&[u8]],
    ours_chunk: &[&[u8]],
    theirs_chunk: &[&[u8]],
    base_range: Range<usize>,
    ours_range: Range<usize>,
    theirs_range: Range<usize>,
    labels: &MergeLabels,
    bytes: &mut Vec<u8>,
    hunks: &mut Vec<ConflictHunk>,
) {
    let ours_equals_base = chunks_eq(ours_chunk, base_chunk);
    let theirs_equals_base = chunks_eq(theirs_chunk, base_chunk);
    let ours_equals_theirs = chunks_eq(ours_chunk, theirs_chunk);

    if ours_equals_theirs {
        // Same change on both sides (or both unchanged): emit one copy.
        emit_lines(bytes, ours_chunk);
        return;
    }
    if ours_equals_base {
        // Only theirs changed.
        emit_lines(bytes, theirs_chunk);
        return;
    }
    if theirs_equals_base {
        // Only ours changed.
        emit_lines(bytes, ours_chunk);
        return;
    }

    // Real conflict — emit diff3-style markers.
    ensure_newline_terminated(bytes);
    bytes.extend_from_slice(b"<<<<<<< ");
    bytes.extend_from_slice(labels.ours.as_bytes());
    bytes.push(b'\n');
    emit_lines(bytes, ours_chunk);
    ensure_newline_terminated(bytes);
    bytes.extend_from_slice(b"||||||| ");
    bytes.extend_from_slice(labels.base.as_bytes());
    bytes.push(b'\n');
    emit_lines(bytes, base_chunk);
    ensure_newline_terminated(bytes);
    bytes.extend_from_slice(b"=======\n");
    emit_lines(bytes, theirs_chunk);
    ensure_newline_terminated(bytes);
    bytes.extend_from_slice(b">>>>>>> ");
    bytes.extend_from_slice(labels.theirs.as_bytes());
    bytes.push(b'\n');

    hunks.push(ConflictHunk {
        base_range,
        ours_range,
        theirs_range,
    });
}

fn emit_lines(bytes: &mut Vec<u8>, lines: &[&[u8]]) {
    for line in lines {
        bytes.extend_from_slice(line);
    }
}

fn chunks_eq(a: &[&[u8]], b: &[&[u8]]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(x, y)| *x == *y)
}

fn ensure_newline_terminated(bytes: &mut Vec<u8>) {
    if !bytes.is_empty() && bytes.last() != Some(&b'\n') {
        bytes.push(b'\n');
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

    fn labels() -> MergeLabels {
        MergeLabels::new("base", "ours", "theirs")
    }

    #[test]
    fn merge_identical_is_clean() {
        let out = three_way_merge(b"a\nb\n", b"a\nb\n", b"a\nb\n", &labels());
        assert_eq!(
            out,
            MergeOutcome::Clean {
                bytes: b"a\nb\n".to_vec()
            }
        );
    }

    #[test]
    fn merge_ours_unchanged_takes_theirs() {
        let out = three_way_merge(b"a\nb\n", b"a\nb\n", b"a\nB\n", &labels());
        assert_eq!(
            out,
            MergeOutcome::Clean {
                bytes: b"a\nB\n".to_vec()
            }
        );
    }

    #[test]
    fn merge_theirs_unchanged_takes_ours() {
        let out = three_way_merge(b"a\nb\n", b"a\nB\n", b"a\nb\n", &labels());
        assert_eq!(
            out,
            MergeOutcome::Clean {
                bytes: b"a\nB\n".to_vec()
            }
        );
    }

    #[test]
    fn merge_both_made_same_change() {
        let out = three_way_merge(b"a\nb\n", b"a\nX\n", b"a\nX\n", &labels());
        assert_eq!(
            out,
            MergeOutcome::Clean {
                bytes: b"a\nX\n".to_vec()
            }
        );
    }

    #[test]
    fn merge_non_overlapping_changes_clean() {
        // ours changes line 1, theirs changes line 3.
        let base = b"a\nb\nc\n";
        let ours = b"A\nb\nc\n";
        let theirs = b"a\nb\nC\n";
        let out = three_way_merge(base, ours, theirs, &labels());
        assert_eq!(
            out,
            MergeOutcome::Clean {
                bytes: b"A\nb\nC\n".to_vec()
            }
        );
    }

    #[test]
    fn merge_overlapping_changes_conflict() {
        let base = b"a\nb\nc\n";
        let ours = b"a\nOURS\nc\n";
        let theirs = b"a\nTHEIRS\nc\n";
        let out = three_way_merge(base, ours, theirs, &labels());
        match out {
            MergeOutcome::Conflicted { bytes, hunks, kind } => {
                assert_eq!(kind, ConflictKind::Text);
                assert_eq!(hunks.len(), 1);
                let text = String::from_utf8(bytes).unwrap();
                assert!(text.contains("<<<<<<< ours"));
                assert!(text.contains("OURS"));
                assert!(text.contains("||||||| base"));
                assert!(text.contains("\nb\n"));
                assert!(text.contains("=======\n"));
                assert!(text.contains("THEIRS"));
                assert!(text.contains(">>>>>>> theirs"));
            }
            MergeOutcome::Clean { .. } => panic!("expected conflict, got Clean"),
        }
    }

    #[test]
    fn merge_add_add_identical_is_clean() {
        let base = b"a\nc\n";
        let ours = b"a\nNEW\nc\n";
        let theirs = b"a\nNEW\nc\n";
        let out = three_way_merge(base, ours, theirs, &labels());
        assert_eq!(
            out,
            MergeOutcome::Clean {
                bytes: b"a\nNEW\nc\n".to_vec()
            }
        );
    }

    #[test]
    fn merge_add_add_different_is_conflict() {
        let base = b"a\nc\n";
        let ours = b"a\nOURS\nc\n";
        let theirs = b"a\nTHEIRS\nc\n";
        let out = three_way_merge(base, ours, theirs, &labels());
        match out {
            MergeOutcome::Conflicted { hunks, kind, .. } => {
                assert_eq!(kind, ConflictKind::Text);
                assert!(!hunks.is_empty());
            }
            MergeOutcome::Clean { .. } => panic!("expected conflict, got Clean"),
        }
    }

    #[test]
    fn merge_modify_delete_conflict() {
        // ours modifies the middle line; theirs deletes it.
        let base = b"a\nb\nc\n";
        let ours = b"a\nB\nc\n";
        let theirs = b"a\nc\n";
        let out = three_way_merge(base, ours, theirs, &labels());
        match out {
            MergeOutcome::Conflicted { hunks, .. } => assert_eq!(hunks.len(), 1),
            MergeOutcome::Clean { .. } => panic!("expected conflict, got Clean"),
        }
    }

    #[test]
    fn merge_binary_equal_fast_path() {
        let out = three_way_merge(b"a\0b", b"a\0X", b"a\0X", &labels());
        assert_eq!(
            out,
            MergeOutcome::Clean {
                bytes: b"a\0X".to_vec()
            }
        );
    }

    #[test]
    fn merge_binary_different_is_conflict() {
        let out = three_way_merge(b"a\0b", b"a\0X", b"a\0Y", &labels());
        match out {
            MergeOutcome::Conflicted { kind, hunks, bytes } => {
                assert_eq!(kind, ConflictKind::Binary);
                assert!(hunks.is_empty());
                assert_eq!(bytes, b"a\0X".to_vec());
            }
            MergeOutcome::Clean { .. } => panic!("expected binary conflict, got Clean"),
        }
    }

    #[test]
    fn merge_disjoint_insertions_both_emitted() {
        // ours inserts between A and B; theirs inserts between B and C.
        let base = b"A\nB\nC\n";
        let ours = b"A\nX\nB\nC\n";
        let theirs = b"A\nB\nY\nC\n";
        let out = three_way_merge(base, ours, theirs, &labels());
        assert_eq!(
            out,
            MergeOutcome::Clean {
                bytes: b"A\nX\nB\nY\nC\n".to_vec()
            }
        );
    }

    #[test]
    fn merge_empty_base_both_add_same_is_clean() {
        let out = three_way_merge(b"", b"hello\n", b"hello\n", &labels());
        assert_eq!(
            out,
            MergeOutcome::Clean {
                bytes: b"hello\n".to_vec()
            }
        );
    }
}
