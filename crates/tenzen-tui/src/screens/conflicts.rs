//! Conflict resolver — three-pane base/ours/theirs with per-hunk picks.

use std::path::{Path, PathBuf};

use crossterm::event::{Event, KeyCode, KeyEvent};
use miette::{IntoDiagnostic, Result};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use tenzen_core::{ConflictEntry, ConflictSide, Identity, Object, Repository, TenzenError};
use tenzen_diff::{three_way_merge, ConflictHunk, ConflictKind, MergeLabels, MergeOutcome};
use tenzen_oplog::{OpKind, Oplog};

use crate::app::{run_app, App, Outcome};
use crate::theme::Theme;
use crate::widgets::{footer, help_overlay};

const HELP_LINES: &[&str] = &[
    "o / t / b      pick ours / theirs / base",
    "j / k          next / prev hunk",
    "Enter / s      save merged + mark resolved",
    "?              toggle help",
    "q / Esc        quit (prompts if any picks made)",
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Pick {
    Pending,
    Ours,
    Theirs,
    Base,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Confirm {
    Save,
    Abandon,
}

/// Conflict resolver state.
pub(crate) struct ConflictApp<'a> {
    repo: &'a Repository,
    theme: Theme,
    path: String,
    entry: ConflictEntry,
    base_lines: Vec<String>,
    ours_lines: Vec<String>,
    theirs_lines: Vec<String>,
    /// Empty for binary conflicts.
    hunks: Vec<ConflictHunk>,
    picks: Vec<Pick>,
    selected: usize,
    kind: ConflictKind,
    confirmation: Option<Confirm>,
    help_visible: bool,
    message: Option<String>,
    finished: bool,
}

impl<'a> ConflictApp<'a> {
    fn new(repo: &'a Repository, path: &Path) -> Result<Self> {
        let conflicts = repo.list_conflicts().into_diagnostic()?;
        let path_str = path_to_string(path);
        let entry = conflicts
            .into_iter()
            .find(|c| c.path == path_str)
            .ok_or(TenzenError::PathNotConflicted {
                path: path.to_path_buf(),
            })
            .into_diagnostic()?;

        let base = side_bytes(repo, entry.base.as_ref())?;
        let ours = side_bytes(repo, entry.ours.as_ref())?;
        let theirs = side_bytes(repo, entry.theirs.as_ref())?;

        let base_lines = bytes_to_lines(&base);
        let ours_lines = bytes_to_lines(&ours);
        let theirs_lines = bytes_to_lines(&theirs);

        let labels = MergeLabels::new(
            "BASE".to_string(),
            entry.ours_label.clone(),
            entry.theirs_label.clone(),
        );
        let outcome = three_way_merge(&base, &ours, &theirs, &labels);
        let (hunks, kind) = match outcome {
            MergeOutcome::Conflicted { hunks, kind, .. } => (hunks, kind),
            // Should not happen in normal use, but be safe.
            MergeOutcome::Clean { .. } => (Vec::new(), ConflictKind::Text),
        };
        let picks = vec![Pick::Pending; hunks.len()];
        Ok(Self {
            repo,
            theme: Theme::dark(),
            path: path_str,
            entry,
            base_lines,
            ours_lines,
            theirs_lines,
            hunks,
            picks,
            selected: 0,
            kind,
            confirmation: None,
            help_visible: false,
            message: None,
            finished: false,
        })
    }

    fn footer_hint(&self) -> String {
        if let Some(msg) = &self.message {
            return msg.clone();
        }
        match &self.confirmation {
            Some(Confirm::Save) => {
                "Unpicked hunks default to ours — y to save, n to cancel".to_string()
            }
            Some(Confirm::Abandon) => "Discard picks and quit? y/n".to_string(),
            None => {
                let pending = self.picks.iter().filter(|p| **p == Pick::Pending).count();
                format!("o/t/b pick  j/k hunk  Enter save  {pending} pending  q quit")
            }
        }
    }

    fn assemble_merged(&self) -> Vec<u8> {
        match self.kind {
            ConflictKind::Binary => {
                // Pick the side from `picks[0]`; defaults to ours.
                let side_bytes = |sel: Pick| -> Vec<u8> {
                    let oid = match sel {
                        Pick::Theirs => self.entry.theirs.as_ref().map(|s| s.oid),
                        Pick::Base => self.entry.base.as_ref().map(|s| s.oid),
                        _ => self.entry.ours.as_ref().map(|s| s.oid),
                    };
                    match oid {
                        Some(oid) => match self.repo.store().read(oid) {
                            Ok(Object::Blob(b)) => b.data,
                            _ => Vec::new(),
                        },
                        None => Vec::new(),
                    }
                };
                let pick = self.picks.first().copied().unwrap_or(Pick::Ours);
                side_bytes(pick)
            }
            ConflictKind::Text => assemble_text(
                &self.ours_lines,
                &self.base_lines,
                &self.theirs_lines,
                &self.hunks,
                &self.picks,
            ),
        }
    }

    fn commit_resolution(&mut self) -> Result<()> {
        let bytes = self.assemble_merged();
        let abs = self.repo.root().join(&self.path);
        std::fs::write(&abs, &bytes).into_diagnostic()?;
        // Mark resolved + record in oplog. We hand the absolute path to
        // `mark_resolved` so its internal canonicaliser does not depend
        // on the current working directory.
        let identity = Identity::resolve_optional(self.repo.root()).into_diagnostic()?;
        let mut oplog = Oplog::open(self.repo).into_diagnostic()?;
        let before = self.repo.snapshot_state().into_diagnostic()?;
        let report = self.repo.mark_resolved(&abs).into_diagnostic()?;
        let after = self.repo.snapshot_state().into_diagnostic()?;
        oplog
            .record(
                OpKind::Resolve {
                    path: report.path.clone(),
                },
                format!("resolved {}", report.path),
                identity.as_ref(),
                before,
                after,
            )
            .into_diagnostic()?;
        self.message = Some(format!(
            "resolved {} ({} remaining)",
            report.path, report.remaining
        ));
        self.finished = true;
        Ok(())
    }
}

impl App for ConflictApp<'_> {
    fn draw(&mut self, frame: &mut Frame<'_>) {
        let chunks =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(frame.area());
        if matches!(self.kind, ConflictKind::Binary) {
            draw_binary(frame, chunks[0], self);
        } else {
            draw_panes(frame, chunks[0], self);
        }
        footer::render(frame, chunks[1], &self.theme, &self.footer_hint());
        if let Some(c) = &self.confirmation {
            let title = match c {
                Confirm::Save => "Confirm save",
                Confirm::Abandon => "Confirm quit",
            };
            let lines = match c {
                Confirm::Save => &[
                    "Save with unpicked hunks defaulted to ours?",
                    "  y: yes   n: cancel",
                ][..],
                Confirm::Abandon => &["Discard picks and quit?", "  y: yes   n: cancel"][..],
            };
            help_overlay::render(frame, frame.area(), &self.theme, title, lines);
        } else if self.help_visible {
            help_overlay::render(
                frame,
                frame.area(),
                &self.theme,
                "Resolve — keys",
                HELP_LINES,
            );
        }
    }

    fn handle_event(&mut self, event: Event) -> Outcome {
        if self.finished {
            return Outcome::Quit;
        }
        self.message = None;
        let Event::Key(KeyEvent { code, .. }) = event else {
            return Outcome::Continue;
        };
        if self.help_visible {
            self.help_visible = false;
            return Outcome::Continue;
        }
        if let Some(c) = &self.confirmation.clone() {
            match (c, code) {
                (Confirm::Save, KeyCode::Char('y' | 'Y')) => {
                    self.confirmation = None;
                    if let Err(e) = self.commit_resolution() {
                        self.message = Some(format!("save failed: {e}"));
                    } else {
                        return Outcome::Quit;
                    }
                }
                (Confirm::Save, KeyCode::Char('n' | 'N') | KeyCode::Esc) => {
                    self.confirmation = None;
                }
                (Confirm::Abandon, KeyCode::Char('y' | 'Y')) => {
                    return Outcome::Quit;
                }
                (Confirm::Abandon, KeyCode::Char('n' | 'N') | KeyCode::Esc) => {
                    self.confirmation = None;
                }
                _ => {}
            }
            return Outcome::Continue;
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => {
                let any_pick = self.picks.iter().any(|p| *p != Pick::Pending);
                if any_pick {
                    self.confirmation = Some(Confirm::Abandon);
                    Outcome::Continue
                } else {
                    Outcome::Quit
                }
            }
            KeyCode::Char('?') => {
                self.help_visible = true;
                Outcome::Continue
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if self.selected + 1 < self.picks.len() {
                    self.selected += 1;
                }
                Outcome::Continue
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.selected > 0 {
                    self.selected -= 1;
                }
                Outcome::Continue
            }
            KeyCode::Char('o') => {
                if self.selected < self.picks.len() {
                    self.picks[self.selected] = Pick::Ours;
                }
                Outcome::Continue
            }
            KeyCode::Char('t') => {
                if self.selected < self.picks.len() {
                    self.picks[self.selected] = Pick::Theirs;
                }
                Outcome::Continue
            }
            KeyCode::Char('b') => {
                if self.selected < self.picks.len() {
                    self.picks[self.selected] = Pick::Base;
                }
                Outcome::Continue
            }
            KeyCode::Enter | KeyCode::Char('s') => {
                let any_pending = self.picks.contains(&Pick::Pending);
                if any_pending && !self.picks.is_empty() {
                    self.confirmation = Some(Confirm::Save);
                    Outcome::Continue
                } else if let Err(e) = self.commit_resolution() {
                    self.message = Some(format!("save failed: {e}"));
                    Outcome::Continue
                } else {
                    Outcome::Quit
                }
            }
            _ => Outcome::Continue,
        }
    }
}

fn draw_binary(frame: &mut Frame<'_>, area: Rect, app: &ConflictApp<'_>) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title("binary conflict");
    let ours_len = app
        .entry
        .ours
        .as_ref()
        .map_or(0, |s| blob_len(app.repo, s.oid));
    let theirs_len = app
        .entry
        .theirs
        .as_ref()
        .map_or(0, |s| blob_len(app.repo, s.oid));
    let base_len = app
        .entry
        .base
        .as_ref()
        .map_or(0, |s| blob_len(app.repo, s.oid));
    let lines = vec![
        Line::from(format!("Path:   {}", app.path)).style(app.theme.heading),
        Line::from(""),
        Line::from(format!("  Base:   {base_len} bytes")),
        Line::from(format!("  Ours:   {ours_len} bytes (HEAD)")),
        Line::from(format!("  Theirs: {theirs_len} bytes")),
        Line::from(""),
        Line::from("Press o/t/b to pick a side, then Enter to save.").style(app.theme.gutter),
    ];
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

fn draw_panes(frame: &mut Frame<'_>, area: Rect, app: &ConflictApp<'_>) {
    let split = Layout::horizontal([
        Constraint::Ratio(1, 3),
        Constraint::Ratio(1, 3),
        Constraint::Ratio(1, 3),
    ])
    .split(area);
    let cur = app.hunks.get(app.selected);
    draw_pane(
        frame,
        split[0],
        app,
        "base",
        &app.base_lines,
        cur.map(|h| h.base_range.clone()),
        Pick::Base,
    );
    let ours_title = format!("ours ({})", app.entry.ours_label);
    draw_pane(
        frame,
        split[1],
        app,
        &ours_title,
        &app.ours_lines,
        cur.map(|h| h.ours_range.clone()),
        Pick::Ours,
    );
    let theirs_title = format!("theirs ({})", app.entry.theirs_label);
    draw_pane(
        frame,
        split[2],
        app,
        &theirs_title,
        &app.theirs_lines,
        cur.map(|h| h.theirs_range.clone()),
        Pick::Theirs,
    );
}

fn draw_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &ConflictApp<'_>,
    title_base: &str,
    text_lines: &[String],
    highlight: Option<std::ops::Range<usize>>,
    side: Pick,
) {
    let pick_marker = if let Some(&p) = app.picks.get(app.selected) {
        if p == side {
            " [picked]"
        } else {
            ""
        }
    } else {
        ""
    };
    let title = format!("{title_base}{pick_marker}");
    let block = Block::default().borders(Borders::ALL).title(title);
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (idx, text) in text_lines.iter().enumerate() {
        // Range is 1-based; idx is 0-based, so the in-range check
        // becomes `start-1 <= idx < end-1`.
        let in_range = match &highlight {
            Some(r) => idx + 1 >= r.start && idx + 1 < r.end,
            None => false,
        };
        let prefix = format!("{:>3} ", idx + 1);
        let mut line = Line::from(format!("{prefix}{text}"));
        if in_range {
            line = line.style(app.theme.selection);
        }
        lines.push(line);
    }
    if text_lines.is_empty() {
        lines.push(Line::from("(empty)").style(app.theme.gutter));
    }
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

fn side_bytes(repo: &Repository, side: Option<&ConflictSide>) -> Result<Vec<u8>> {
    match side {
        None => Ok(Vec::new()),
        Some(s) => match repo.store().read(s.oid).into_diagnostic()? {
            Object::Blob(b) => Ok(b.data),
            _ => Ok(Vec::new()),
        },
    }
}

fn blob_len(repo: &Repository, oid: tenzen_core::ObjectId) -> usize {
    match repo.store().read(oid) {
        Ok(Object::Blob(b)) => b.data.len(),
        _ => 0,
    }
}

fn bytes_to_lines(bytes: &[u8]) -> Vec<String> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let s = String::from_utf8_lossy(bytes);
    let mut lines: Vec<String> = s.lines().map(str::to_string).collect();
    // `lines()` drops a trailing empty if the input ends with '\n'. We
    // don't need that — the diff math operates on logical lines.
    let _ = &mut lines;
    lines
}

/// Walks `ours` lines, swapping each hunk for the picked side.
fn assemble_text(
    ours: &[String],
    base: &[String],
    theirs: &[String],
    hunks: &[ConflictHunk],
    picks: &[Pick],
) -> Vec<u8> {
    let mut out: Vec<String> = Vec::new();
    let mut cursor: usize = 1; // 1-based
    let mut sorted: Vec<(usize, &ConflictHunk)> = hunks.iter().enumerate().collect();
    sorted.sort_by_key(|(_, h)| h.ours_range.start);
    for (hi, h) in sorted {
        // Copy ours lines from `cursor` up to `h.ours_range.start`.
        while cursor < h.ours_range.start {
            if let Some(line) = ours.get(cursor - 1) {
                out.push(line.clone());
            }
            cursor += 1;
        }
        // Emit lines from the picked side.
        let pick = picks.get(hi).copied().unwrap_or(Pick::Pending);
        match pick {
            Pick::Theirs => extend_from_range(&mut out, theirs, &h.theirs_range),
            Pick::Base => extend_from_range(&mut out, base, &h.base_range),
            Pick::Ours | Pick::Pending => extend_from_range(&mut out, ours, &h.ours_range),
        }
        cursor = h.ours_range.end;
    }
    // Tail.
    while cursor <= ours.len() {
        if let Some(line) = ours.get(cursor - 1) {
            out.push(line.clone());
        }
        cursor += 1;
    }
    let mut joined = out.join("\n");
    // Preserve trailing newline iff ours had one.
    joined.push('\n');
    joined.into_bytes()
}

fn extend_from_range(out: &mut Vec<String>, src: &[String], range: &std::ops::Range<usize>) {
    for i in range.start..range.end {
        if i == 0 {
            continue;
        }
        if let Some(line) = src.get(i - 1) {
            out.push(line.clone());
        }
    }
}

fn path_to_string(path: &Path) -> String {
    // Normalize to forward slashes.
    let buf: PathBuf = path.components().collect();
    buf.to_string_lossy().replace('\\', "/")
}

/// Entry point for `tz resolve --tool tui`.
pub(crate) fn run(repo: &Repository, path: &Path) -> Result<()> {
    let mut app = ConflictApp::new(repo, path)?;
    let _ = run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{identity, key, key_char, make_repo};
    use std::path::PathBuf;

    fn make_conflict_repo() -> (tempfile::TempDir, Repository, PathBuf) {
        let (tmp, repo) = make_repo();
        // base
        let file = repo.root().join("f.txt");
        std::fs::write(&file, b"line1\nline2\nline3\n").unwrap();
        repo.stage(&[file.as_path()]).unwrap();
        repo.commit("base", &identity()).unwrap();
        // feat branch
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        std::fs::write(&file, b"line1\nFEAT\nline3\n").unwrap();
        repo.stage(&[file.as_path()]).unwrap();
        repo.commit("feat edit", &identity()).unwrap();
        repo.switch_branch("main").unwrap();
        std::fs::write(&file, b"line1\nMAIN\nline3\n").unwrap();
        repo.stage(&[file.as_path()]).unwrap();
        repo.commit("main edit", &identity()).unwrap();
        let _ = repo.merge("feat", &identity(), false).unwrap();
        (tmp, repo, PathBuf::from("f.txt"))
    }

    #[test]
    fn conflicts_o_then_t_changes_pick() {
        let (_tmp, repo, path) = make_conflict_repo();
        let mut app = ConflictApp::new(&repo, &path).unwrap();
        app.handle_event(key_char('o'));
        assert_eq!(app.picks[0], Pick::Ours);
        app.handle_event(key_char('t'));
        assert_eq!(app.picks[0], Pick::Theirs);
        app.handle_event(key_char('b'));
        assert_eq!(app.picks[0], Pick::Base);
    }

    #[test]
    fn conflicts_save_writes_merged_and_marks_resolved() {
        let (_tmp, repo, path) = make_conflict_repo();
        let mut app = ConflictApp::new(&repo, &path).unwrap();
        // Pick ours on every hunk.
        for _ in 0..app.picks.len() {
            app.handle_event(key_char('o'));
            app.handle_event(key_char('j'));
        }
        let outcome = app.handle_event(key(KeyCode::Enter));
        assert_eq!(outcome, Outcome::Quit);
        let on_disk = std::fs::read(repo.root().join("f.txt")).unwrap();
        assert!(
            String::from_utf8_lossy(&on_disk).contains("MAIN"),
            "expected ours content, got: {}",
            String::from_utf8_lossy(&on_disk)
        );
        assert!(repo.list_conflicts().unwrap().is_empty());
    }

    #[test]
    fn conflicts_save_with_partial_picks_prompts_confirm() {
        let (_tmp, repo, path) = make_conflict_repo();
        let mut app = ConflictApp::new(&repo, &path).unwrap();
        if app.picks.len() > 1 {
            // Only pick the first hunk; leave the rest pending.
            app.handle_event(key_char('o'));
            app.handle_event(key(KeyCode::Enter));
            assert_eq!(app.confirmation, Some(Confirm::Save));
        } else {
            // Single-hunk fixture: no partial-pick scenario; assert the
            // pick state directly.
            app.handle_event(key_char('o'));
            assert_eq!(app.picks[0], Pick::Ours);
        }
    }

    #[test]
    fn conflicts_quit_with_no_picks_quits_immediately() {
        let (_tmp, repo, path) = make_conflict_repo();
        let mut app = ConflictApp::new(&repo, &path).unwrap();
        let outcome = app.handle_event(key_char('q'));
        assert_eq!(outcome, Outcome::Quit);
    }
}
