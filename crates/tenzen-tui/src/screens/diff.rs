//! Diff viewer — unified + split + syntax-highlight + word-level diff.

use std::path::PathBuf;

use crossterm::event::{Event, KeyCode, KeyEvent};
use miette::{IntoDiagnostic, Result};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span as RatatuiSpan};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use tenzen_core::{Object, ObjectId, Repository, TenzenError, TreeChange, WorktreeChange};
use tenzen_diff::{diff_text, DiffOutput, Hunk, HunkLine};

use crate::app::{run_app, App, Outcome};
use crate::highlight::{self, Span as HlSpan};
use crate::theme::{self, Theme};
use crate::widgets::{footer, help_overlay};
use crate::wordy::{word_diff, WordPiece};

const HELP_LINES: &[&str] = &[
    "j / k          scroll one line",
    "PgDn / PgUp    page scroll",
    "n / p          next / previous hunk",
    "g / G          top / bottom",
    "Tab / BackTab  next / previous file",
    "S              toggle unified / split",
    "Ctrl+T         rotate theme (auto/dark/light)",
    "?              toggle help",
    "q / Esc        quit",
];

const CONTEXT_LINES: usize = 3;
const MAX_ROWS_PER_FILE: usize = 5000;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum LayoutMode {
    Unified,
    Split,
}

/// Pre-rendered representation of one file's diff.
struct DiffFile {
    path: String,
    rows: Vec<DiffRow>,
    /// Line indices (into `rows`) where a hunk header sits.
    hunk_offsets: Vec<u16>,
}

#[derive(Clone, Debug)]
enum DiffRow {
    Header(String),
    HunkHeader(String),
    Context {
        line: String,
    },
    Add {
        line: String,
        pieces: Option<Vec<WordPiece>>,
    },
    Remove {
        line: String,
        pieces: Option<Vec<WordPiece>>,
    },
    Binary,
    Truncated,
}

/// Diff viewer state.
pub(crate) struct DiffApp {
    theme: Theme,
    repo_root: PathBuf,
    files: Vec<DiffFile>,
    file_idx: usize,
    scroll: u16,
    layout_mode: LayoutMode,
    help_visible: bool,
}

impl DiffApp {
    fn new(repo: &Repository, staged: bool, paths: &[PathBuf]) -> Result<Self> {
        let filter = resolve_path_filter(repo, paths)?;
        let files = if staged {
            let changes = repo.diff_staged().into_diagnostic()?;
            build_files_from_tree(repo, &changes, filter.as_ref())?
        } else {
            let changes = repo.diff_unstaged().into_diagnostic()?;
            build_files_from_worktree(repo, &changes, filter.as_ref())?
        };
        Ok(Self {
            theme: Theme::resolve(Some(repo.root())),
            repo_root: repo.root().to_path_buf(),
            files,
            file_idx: 0,
            scroll: 0,
            layout_mode: LayoutMode::Unified,
            help_visible: false,
        })
    }

    fn current_file(&self) -> Option<&DiffFile> {
        self.files.get(self.file_idx)
    }

    fn next_hunk(&mut self) {
        if let Some(file) = self.current_file() {
            let next = file
                .hunk_offsets
                .iter()
                .find(|&&o| o > self.scroll)
                .copied();
            if let Some(o) = next {
                self.scroll = o;
            }
        }
    }

    fn prev_hunk(&mut self) {
        if let Some(file) = self.current_file() {
            let prev = file
                .hunk_offsets
                .iter()
                .rev()
                .find(|&&o| o < self.scroll)
                .copied();
            if let Some(o) = prev {
                self.scroll = o;
            }
        }
    }

    fn footer_hint(&self) -> String {
        let mode = match self.layout_mode {
            LayoutMode::Unified => "unified",
            LayoutMode::Split => "split",
        };
        format!("j/k scroll  n/p hunk  Tab file  S {mode}  ?: help  q: quit")
    }
}

impl App for DiffApp {
    fn draw(&mut self, frame: &mut Frame<'_>) {
        let chunks =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(frame.area());
        let area = chunks[0];
        let split = Layout::horizontal([Constraint::Length(24), Constraint::Min(0)]).split(area);
        draw_file_list(frame, split[0], self);
        match self.layout_mode {
            LayoutMode::Unified => draw_unified(frame, split[1], self),
            LayoutMode::Split => draw_split(frame, split[1], self),
        }
        footer::render(frame, chunks[1], &self.theme, &self.footer_hint());
        if self.help_visible {
            help_overlay::render(frame, frame.area(), &self.theme, "Diff — keys", HELP_LINES);
        }
    }

    fn handle_event(&mut self, event: Event) -> Outcome {
        let Event::Key(key) = event else {
            return Outcome::Continue;
        };
        if theme::try_handle_toggle(key, &mut self.theme, Some(self.repo_root.as_path())) {
            return Outcome::Continue;
        }
        let KeyEvent { code, .. } = key;
        if self.help_visible {
            self.help_visible = false;
            return Outcome::Continue;
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => Outcome::Quit,
            KeyCode::Char('?') => {
                self.help_visible = true;
                Outcome::Continue
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.scroll = self.scroll.saturating_add(1);
                Outcome::Continue
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.scroll = self.scroll.saturating_sub(1);
                Outcome::Continue
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_add(10);
                Outcome::Continue
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(10);
                Outcome::Continue
            }
            KeyCode::Char('n') => {
                self.next_hunk();
                Outcome::Continue
            }
            KeyCode::Char('p') => {
                self.prev_hunk();
                Outcome::Continue
            }
            KeyCode::Char('g') => {
                self.scroll = 0;
                Outcome::Continue
            }
            KeyCode::Char('G') => {
                if let Some(file) = self.current_file() {
                    self.scroll = file.rows.len().saturating_sub(1) as u16;
                }
                Outcome::Continue
            }
            KeyCode::Tab | KeyCode::Right => {
                if self.file_idx + 1 < self.files.len() {
                    self.file_idx += 1;
                    self.scroll = 0;
                }
                Outcome::Continue
            }
            KeyCode::BackTab | KeyCode::Left => {
                if self.file_idx > 0 {
                    self.file_idx -= 1;
                    self.scroll = 0;
                }
                Outcome::Continue
            }
            KeyCode::Char('S') => {
                self.layout_mode = match self.layout_mode {
                    LayoutMode::Unified => LayoutMode::Split,
                    LayoutMode::Split => LayoutMode::Unified,
                };
                Outcome::Continue
            }
            _ => Outcome::Continue,
        }
    }
}

fn build_files_from_tree(
    repo: &Repository,
    changes: &[TreeChange],
    filter: Option<&Vec<String>>,
) -> Result<Vec<DiffFile>> {
    let mut out = Vec::new();
    for c in changes {
        if !path_allowed(filter, &c.path) {
            continue;
        }
        let old = read_or_empty(repo, c.old_oid)?;
        let new = read_or_empty(repo, c.new_oid)?;
        out.push(build_file(&c.path, &old, &new));
    }
    Ok(out)
}

fn build_files_from_worktree(
    repo: &Repository,
    changes: &[WorktreeChange],
    filter: Option<&Vec<String>>,
) -> Result<Vec<DiffFile>> {
    let mut out = Vec::new();
    for c in changes {
        if !path_allowed(filter, &c.path) {
            continue;
        }
        let old = read_or_empty(repo, c.index_oid)?;
        let new = c.working_bytes.clone().unwrap_or_default();
        out.push(build_file(&c.path, &old, &new));
    }
    Ok(out)
}

fn read_or_empty(repo: &Repository, oid: Option<ObjectId>) -> Result<Vec<u8>> {
    match oid {
        None => Ok(Vec::new()),
        Some(oid) => match repo.store().read(oid).into_diagnostic()? {
            Object::Blob(b) => Ok(b.data),
            other => Err(miette::miette!("expected blob, got {:?}", other.kind())),
        },
    }
}

fn build_file(path: &str, old: &[u8], new: &[u8]) -> DiffFile {
    let out = diff_text(old, new, CONTEXT_LINES);
    let mut rows: Vec<DiffRow> = Vec::new();
    let mut hunk_offsets: Vec<u16> = Vec::new();
    rows.push(DiffRow::Header(format!("diff --tz a/{path} b/{path}")));
    match out {
        DiffOutput::Identical => rows.push(DiffRow::Context {
            line: "(no changes)".to_string(),
        }),
        DiffOutput::Binary => rows.push(DiffRow::Binary),
        DiffOutput::Text { hunks, .. } => {
            for h in &hunks {
                if rows.len() >= MAX_ROWS_PER_FILE {
                    rows.push(DiffRow::Truncated);
                    break;
                }
                hunk_offsets.push(rows.len() as u16);
                rows.push(DiffRow::HunkHeader(format_hunk_header(h)));
                pair_lines_into_rows(&h.lines, &mut rows);
            }
        }
    }
    DiffFile {
        path: path.to_string(),
        rows,
        hunk_offsets,
    }
}

fn format_hunk_header(h: &Hunk) -> String {
    format!(
        "@@ -{},{} +{},{} @@",
        h.old_start, h.old_lines, h.new_start, h.new_lines
    )
}

/// Walks `lines`, pairing each `Remove` immediately followed by an
/// `Add` and computing word-level diff pieces between them.
fn pair_lines_into_rows(lines: &[HunkLine], rows: &mut Vec<DiffRow>) {
    let mut i = 0;
    while i < lines.len() {
        match &lines[i] {
            HunkLine::Context(s) => rows.push(DiffRow::Context { line: s.clone() }),
            HunkLine::Remove(rem) => {
                // Peek for a paired Add.
                if let Some(HunkLine::Add(add)) = lines.get(i + 1) {
                    let rem_pieces = word_diff(rem, add);
                    rows.push(DiffRow::Remove {
                        line: rem.clone(),
                        pieces: Some(rem_pieces.clone()),
                    });
                    rows.push(DiffRow::Add {
                        line: add.clone(),
                        pieces: Some(rem_pieces),
                    });
                    i += 2;
                    continue;
                }
                rows.push(DiffRow::Remove {
                    line: rem.clone(),
                    pieces: None,
                });
            }
            HunkLine::Add(s) => rows.push(DiffRow::Add {
                line: s.clone(),
                pieces: None,
            }),
        }
        i += 1;
    }
}

fn draw_file_list(frame: &mut Frame<'_>, area: Rect, app: &DiffApp) {
    let block = Block::default().borders(Borders::ALL).title("files");
    let mut lines: Vec<Line<'static>> = Vec::new();
    if app.files.is_empty() {
        lines.push(Line::from("(no changes)").style(app.theme.gutter));
    }
    for (i, f) in app.files.iter().enumerate() {
        let marker = if i == app.file_idx { ">" } else { " " };
        let text = format!("{marker} {}", f.path);
        let mut line = Line::from(text);
        if i == app.file_idx {
            line = line.style(app.theme.selection);
        }
        lines.push(line);
    }
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

fn draw_unified(frame: &mut Frame<'_>, area: Rect, app: &DiffApp) {
    let block = Block::default().borders(Borders::ALL).title("diff");
    let lines: Vec<Line<'static>> = if let Some(file) = app.current_file() {
        file.rows
            .iter()
            .map(|row| render_row(row, &file.path, &app.theme, RowSide::Both))
            .collect()
    } else {
        vec![Line::from("(no files)").style(app.theme.gutter)]
    };
    let paragraph = Paragraph::new(lines).block(block).scroll((app.scroll, 0));
    frame.render_widget(paragraph, area);
}

fn draw_split(frame: &mut Frame<'_>, area: Rect, app: &DiffApp) {
    let block = Block::default().borders(Borders::ALL).title("split");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let split =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).split(inner);
    let (left_lines, right_lines) = if let Some(file) = app.current_file() {
        let mut left = Vec::new();
        let mut right = Vec::new();
        for row in &file.rows {
            match row {
                DiffRow::Header(s) => {
                    let header = Line::from(s.clone()).style(app.theme.heading);
                    left.push(header.clone());
                    right.push(header);
                }
                DiffRow::HunkHeader(s) => {
                    let header = Line::from(s.clone()).style(app.theme.heading);
                    left.push(header.clone());
                    right.push(header);
                }
                DiffRow::Context { line } => {
                    let l = render_text_line(line, &file.path, app.theme.context);
                    left.push(l.clone());
                    right.push(l);
                }
                DiffRow::Remove { line, pieces } => {
                    left.push(render_pieced(
                        line,
                        pieces.as_deref(),
                        app.theme.removal,
                        app.theme.removal_strong,
                        Side::Old,
                    ));
                    right.push(Line::from(""));
                }
                DiffRow::Add { line, pieces } => {
                    left.push(Line::from(""));
                    right.push(render_pieced(
                        line,
                        pieces.as_deref(),
                        app.theme.addition,
                        app.theme.addition_strong,
                        Side::New,
                    ));
                }
                DiffRow::Binary => {
                    let l = Line::from("(binary)").style(app.theme.gutter);
                    left.push(l.clone());
                    right.push(l);
                }
                DiffRow::Truncated => {
                    let l = Line::from("(diff truncated)").style(app.theme.gutter);
                    left.push(l.clone());
                    right.push(l);
                }
            }
        }
        (left, right)
    } else {
        (
            vec![Line::from("(no files)").style(app.theme.gutter)],
            vec![Line::from("(no files)").style(app.theme.gutter)],
        )
    };
    let left = Paragraph::new(left_lines).scroll((app.scroll, 0));
    let right = Paragraph::new(right_lines).scroll((app.scroll, 0));
    frame.render_widget(left, split[0]);
    frame.render_widget(right, split[1]);
}

enum RowSide {
    Both,
}

#[derive(Copy, Clone)]
enum Side {
    Old,
    New,
}

fn render_row(row: &DiffRow, path: &str, theme: &Theme, _side: RowSide) -> Line<'static> {
    match row {
        DiffRow::Header(s) => Line::from(s.clone()).style(theme.heading),
        DiffRow::HunkHeader(s) => Line::from(s.clone()).style(theme.heading),
        DiffRow::Context { line } => render_text_line(line, path, theme.context),
        DiffRow::Add { line, pieces } => render_pieced(
            line,
            pieces.as_deref(),
            theme.addition,
            theme.addition_strong,
            Side::New,
        )
        .style(theme.addition),
        DiffRow::Remove { line, pieces } => render_pieced(
            line,
            pieces.as_deref(),
            theme.removal,
            theme.removal_strong,
            Side::Old,
        )
        .style(theme.removal),
        DiffRow::Binary => Line::from("(binary)").style(theme.gutter),
        DiffRow::Truncated => Line::from("(diff truncated)").style(theme.gutter),
    }
}

/// Renders a line with the syntax color applied per substring.
fn render_text_line(line: &str, path: &str, base_style: Style) -> Line<'static> {
    let hl = highlight::highlight_line(path, line);
    let prefix = RatatuiSpan::raw("  ");
    let spans = std::iter::once(prefix)
        .chain(
            hl.into_iter()
                .map(|HlSpan { color, text }| RatatuiSpan::styled(text, base_style.fg(color))),
        )
        .collect::<Vec<_>>();
    Line::from(spans)
}

/// Renders an `Add`/`Remove` line, applying `strong_style` to word
/// pieces that differ. `Side::Old` consumes `Removed`/`Common` pieces;
/// `Side::New` consumes `Added`/`Common`.
fn render_pieced(
    line: &str,
    pieces: Option<&[WordPiece]>,
    base: Style,
    strong: Style,
    side: Side,
) -> Line<'static> {
    let prefix = match side {
        Side::Old => "- ",
        Side::New => "+ ",
    };
    let mut spans: Vec<RatatuiSpan<'static>> = vec![RatatuiSpan::styled(prefix.to_string(), base)];
    if let Some(pieces) = pieces {
        for p in pieces {
            match (p, side) {
                (WordPiece::Common(t), _) => spans.push(RatatuiSpan::styled(t.clone(), base)),
                (WordPiece::Removed(t), Side::Old) => {
                    spans.push(RatatuiSpan::styled(t.clone(), strong));
                }
                (WordPiece::Added(t), Side::New) => {
                    spans.push(RatatuiSpan::styled(t.clone(), strong));
                }
                _ => {}
            }
        }
    } else {
        spans.push(RatatuiSpan::styled(line.to_string(), base));
    }
    Line::from(spans)
}

fn resolve_path_filter(repo: &Repository, inputs: &[PathBuf]) -> Result<Option<Vec<String>>> {
    if inputs.is_empty() {
        return Ok(None);
    }
    let canonical_root = repo.root().canonicalize().into_diagnostic()?;
    let mut out = Vec::new();
    for input in inputs {
        let absolute = if input.is_absolute() {
            input.clone()
        } else {
            std::env::current_dir().into_diagnostic()?.join(input)
        };
        let rel = absolute
            .strip_prefix(&canonical_root)
            .map_err(|_| TenzenError::PathOutsideRepo {
                path: input.clone(),
            })
            .into_diagnostic()?;
        let s = rel
            .components()
            .filter_map(|c| {
                if let std::path::Component::Normal(n) = c {
                    n.to_str().map(str::to_string)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        out.push(s);
    }
    Ok(Some(out))
}

fn path_allowed(filter: Option<&Vec<String>>, path: &str) -> bool {
    match filter {
        None => true,
        Some(list) => list.iter().any(|prefix| {
            prefix.is_empty() || path == prefix || path.starts_with(&format!("{prefix}/"))
        }),
    }
}

/// Entry point for `tz diff --ui`.
pub(crate) fn run(repo: &Repository, staged: bool, paths: &[PathBuf]) -> Result<()> {
    let mut app = DiffApp::new(repo, staged, paths)?;
    let _ = run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{
        buf_text, key_char, make_repo, render, stage_commit, write_file,
    };

    fn rust_modify(repo: &Repository) {
        // commit then modify in working tree.
        let _ = stage_commit(repo, "main.rs", b"fn main() { let a = 1; }\n", "init");
        write_file(repo, "main.rs", b"fn main() { let a = 2; }\n");
    }

    #[test]
    fn diff_renders_unified_format() {
        let (_tmp, repo) = make_repo();
        rust_modify(&repo);
        let mut app = DiffApp::new(&repo, false, &[]).unwrap();
        let buf = render(&mut app, 120, 30);
        let text = buf_text(&buf);
        assert!(text.contains("@@"), "expected @@ marker, got: {text}");
        assert!(text.contains('-'), "expected - line");
        assert!(text.contains('+'), "expected + line");
    }

    #[test]
    fn diff_n_jumps_to_next_hunk() {
        let (_tmp, repo) = make_repo();
        // Two hunks separated by enough context lines.
        let initial = b"line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n";
        let _ = stage_commit(&repo, "f.txt", initial, "init");
        let edited = b"X\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nY\n";
        write_file(&repo, "f.txt", edited);

        let mut app = DiffApp::new(&repo, false, &[]).unwrap();
        let file = app.current_file().unwrap();
        assert!(file.hunk_offsets.len() >= 2, "expected at least 2 hunks");
        assert_eq!(app.scroll, 0);
        app.handle_event(key_char('n'));
        assert!(app.scroll > 0);
    }

    #[test]
    fn diff_s_toggles_split() {
        let (_tmp, repo) = make_repo();
        rust_modify(&repo);
        let mut app = DiffApp::new(&repo, false, &[]).unwrap();
        assert_eq!(app.layout_mode, LayoutMode::Unified);
        app.handle_event(key_char('S'));
        assert_eq!(app.layout_mode, LayoutMode::Split);
        app.handle_event(key_char('S'));
        assert_eq!(app.layout_mode, LayoutMode::Unified);
    }

    #[test]
    fn diff_word_level_pairs_remove_and_add() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "f.txt", b"hello world\n", "init");
        write_file(&repo, "f.txt", b"hello there\n");

        let app = DiffApp::new(&repo, false, &[]).unwrap();
        let file = app.current_file().unwrap();
        // Find the paired remove/add: both should carry `pieces`.
        let mut paired = false;
        for row in &file.rows {
            if let DiffRow::Remove {
                pieces: Some(p), ..
            } = row
            {
                if p.iter()
                    .any(|w| matches!(w, WordPiece::Common(s) if s.contains("hello")))
                {
                    paired = true;
                }
            }
        }
        assert!(paired, "expected paired remove/add with word pieces");
    }

    #[test]
    fn diff_syntax_highlight_colorizes_rust_keyword() {
        let (_tmp, repo) = make_repo();
        rust_modify(&repo);
        let app = DiffApp::new(&repo, false, &[]).unwrap();
        // The render path uses highlight::highlight_line; verify that
        // a known Rust line gets multi-color spans.
        let spans = crate::highlight::highlight_line("main.rs", "fn main()");
        assert!(spans.len() > 1, "expected highlighter to split tokens");
        let _ = app; // silence unused
    }
}
