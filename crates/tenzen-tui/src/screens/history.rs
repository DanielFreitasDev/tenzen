//! History viewer — ASCII graph + commit list + detail + search.

use crossterm::event::{Event, KeyCode, KeyEvent};
use miette::{IntoDiagnostic, Result};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span as RatatuiSpan};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use tenzen_core::{CommitAuthor, HeadState, ObjectId, Repository, TreeChangeKind};

use crate::app::{run_app, App, Outcome};
use crate::graph::{self, GraphRow};
use crate::theme::{self, Theme};
use crate::widgets::footer;
use crate::widgets::help_overlay;
use crate::widgets::prompt::{Prompt, PromptOutcome};

const HELP_LINES: &[&str] = &[
    "j / k       move selection",
    "J / K       scroll detail pane",
    "g / G       first / last commit",
    "/           open search prompt",
    "Ctrl+T      rotate theme (auto/dark/light)",
    "?           toggle help",
    "q / Esc     quit",
];

const HISTORY_LIMIT: usize = 1000;

/// One commit in the rendered list.
struct HistoryEntry {
    oid: ObjectId,
    short_oid: String,
    subject: String,
    author: CommitAuthor,
    body: String,
    graph_row: GraphRow,
    /// Lazily populated when the entry becomes selected.
    changed_paths: Option<Vec<(String, ChangeKind)>>,
}

#[derive(Copy, Clone, Debug)]
enum ChangeKind {
    Add,
    Modify,
    Delete,
    ModeChange,
}

impl ChangeKind {
    fn marker(self) -> char {
        match self {
            Self::Add => '+',
            Self::Modify => 'M',
            Self::Delete => '-',
            Self::ModeChange => 'C',
        }
    }
}

/// History viewer state.
pub(crate) struct HistoryApp<'a> {
    repo: &'a Repository,
    theme: Theme,
    entries: Vec<HistoryEntry>,
    /// Indices into `entries` that match the active search filter (or
    /// the full range when no filter is active).
    visible: Vec<usize>,
    selected: usize,
    detail_scroll: u16,
    search: Option<Prompt>,
    help_visible: bool,
}

impl<'a> HistoryApp<'a> {
    fn new(repo: &'a Repository) -> Result<Self> {
        let head_oid = match repo.refs().read_head().into_diagnostic()? {
            HeadState::Symref { target, .. } => target,
            HeadState::Detached(oid) => Some(oid),
        };
        let mut entries: Vec<HistoryEntry> = Vec::new();
        if let Some(start) = head_oid {
            let (rows, commits) = graph::lay_out(repo, start, HISTORY_LIMIT).into_diagnostic()?;
            for (row, (oid, commit)) in rows.into_iter().zip(commits.into_iter()) {
                let subject = commit.message.lines().next().unwrap_or("").to_string();
                let body = commit.message.clone();
                let short_oid = oid.to_hex()[..7].to_string();
                entries.push(HistoryEntry {
                    oid,
                    short_oid,
                    subject,
                    author: commit.author.clone(),
                    body,
                    graph_row: row,
                    changed_paths: None,
                });
            }
        }
        let visible: Vec<usize> = (0..entries.len()).collect();
        Ok(Self {
            repo,
            theme: Theme::resolve(Some(repo.root())),
            entries,
            visible,
            selected: 0,
            detail_scroll: 0,
            search: None,
            help_visible: false,
        })
    }

    fn current(&self) -> Option<&HistoryEntry> {
        let &idx = self.visible.get(self.selected)?;
        self.entries.get(idx)
    }

    fn ensure_changed_paths(&mut self) {
        let Some(&idx) = self.visible.get(self.selected) else {
            return;
        };
        if self.entries[idx].changed_paths.is_some() {
            return;
        }
        let oid = self.entries[idx].oid;
        // The commit's first parent (None for root commits).
        let parent = match self.repo.store().read(oid) {
            Ok(tenzen_core::Object::Commit(c)) => c.parents.first().copied(),
            _ => None,
        };
        let paths = match self.repo.diff_trees(parent, Some(oid)) {
            Ok(changes) => changes
                .into_iter()
                .map(|c| {
                    let kind = match c.kind {
                        TreeChangeKind::Added => ChangeKind::Add,
                        TreeChangeKind::Modified => ChangeKind::Modify,
                        TreeChangeKind::Deleted => ChangeKind::Delete,
                        TreeChangeKind::ModeChange => ChangeKind::ModeChange,
                    };
                    (c.path, kind)
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        self.entries[idx].changed_paths = Some(paths);
    }

    fn apply_search(&mut self) {
        let query = self
            .search
            .as_ref()
            .map(|p| p.text.clone())
            .unwrap_or_default();
        if query.is_empty() {
            self.visible = (0..self.entries.len()).collect();
        } else {
            let q = query.to_lowercase();
            self.visible = self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| {
                    let subject = e.subject.to_lowercase();
                    let author = e.author.name.to_lowercase();
                    let hex = e.oid.to_hex();
                    if subject.contains(&q) || author.contains(&q) || hex.starts_with(&query) {
                        Some(i)
                    } else {
                        None
                    }
                })
                .collect();
        }
        if self.selected >= self.visible.len() {
            self.selected = self.visible.len().saturating_sub(1);
        }
    }

    fn footer_hint(&self) -> String {
        if let Some(prompt) = &self.search {
            return format!("/ {}", prompt.text);
        }
        "j/k commit  J/K detail  / search  ?: help  q: quit".to_string()
    }
}

impl App for HistoryApp<'_> {
    fn draw(&mut self, frame: &mut Frame<'_>) {
        self.ensure_changed_paths();
        let chunks =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(frame.area());
        let split = Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(chunks[0]);
        draw_list(frame, split[0], self);
        draw_detail(frame, split[1], self);
        footer::render(frame, chunks[1], &self.theme, &self.footer_hint());
        if self.help_visible {
            help_overlay::render(
                frame,
                frame.area(),
                &self.theme,
                "History — keys",
                HELP_LINES,
            );
        }
    }

    fn handle_event(&mut self, event: Event) -> Outcome {
        let Event::Key(key) = event else {
            return Outcome::Continue;
        };
        // Ctrl+T rotates the theme. Only honour it when no modal capture
        // is active (prompt or help overlay would shadow the typed key).
        if self.search.is_none()
            && !self.help_visible
            && theme::try_handle_toggle(key, &mut self.theme, Some(self.repo.root()))
        {
            return Outcome::Continue;
        }
        if self.help_visible {
            self.help_visible = false;
            return Outcome::Continue;
        }
        if let Some(prompt) = self.search.as_mut() {
            match prompt.handle_key(key) {
                PromptOutcome::Edited => {
                    self.apply_search();
                }
                PromptOutcome::Submit => {
                    self.search = None;
                }
                PromptOutcome::Cancel => {
                    self.search = None;
                    self.visible = (0..self.entries.len()).collect();
                    if self.selected >= self.visible.len() {
                        self.selected = self.visible.len().saturating_sub(1);
                    }
                }
                PromptOutcome::Ignored => {}
            }
            return Outcome::Continue;
        }
        let KeyEvent { code, .. } = key;
        match code {
            KeyCode::Char('q') | KeyCode::Esc => Outcome::Quit,
            KeyCode::Char('?') => {
                self.help_visible = true;
                Outcome::Continue
            }
            KeyCode::Char('/') => {
                self.search = Some(Prompt::new());
                Outcome::Continue
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if self.selected + 1 < self.visible.len() {
                    self.selected += 1;
                    self.detail_scroll = 0;
                }
                Outcome::Continue
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.selected > 0 {
                    self.selected -= 1;
                    self.detail_scroll = 0;
                }
                Outcome::Continue
            }
            KeyCode::Char('J') => {
                self.detail_scroll = self.detail_scroll.saturating_add(1);
                Outcome::Continue
            }
            KeyCode::Char('K') => {
                self.detail_scroll = self.detail_scroll.saturating_sub(1);
                Outcome::Continue
            }
            KeyCode::Char('g') => {
                self.selected = 0;
                self.detail_scroll = 0;
                Outcome::Continue
            }
            KeyCode::Char('G') => {
                if !self.visible.is_empty() {
                    self.selected = self.visible.len() - 1;
                }
                self.detail_scroll = 0;
                Outcome::Continue
            }
            KeyCode::PageDown => {
                self.selected = (self.selected + 10).min(self.visible.len().saturating_sub(1));
                Outcome::Continue
            }
            KeyCode::PageUp => {
                self.selected = self.selected.saturating_sub(10);
                Outcome::Continue
            }
            _ => Outcome::Continue,
        }
    }
}

fn draw_list(frame: &mut Frame<'_>, area: Rect, app: &HistoryApp<'_>) {
    let block = Block::default().borders(Borders::ALL).title("history");
    let mut lines: Vec<Line<'static>> = Vec::new();
    if app.visible.is_empty() {
        lines.push(Line::from("(no commits yet)").style(app.theme.gutter));
    }
    for (i, &idx) in app.visible.iter().enumerate() {
        let entry = &app.entries[idx];
        let marker = if i == app.selected { ">" } else { " " };
        // Style each char in the gutter by its lane color.
        let mut spans: Vec<RatatuiSpan<'static>> = vec![RatatuiSpan::raw(format!("{marker} "))];
        for (col, ch) in entry.graph_row.gutter.chars().enumerate() {
            let style = if ch == ' ' {
                app.theme.context
            } else {
                let lane = col / 2;
                app.theme.graph[lane % app.theme.graph.len()]
            };
            spans.push(RatatuiSpan::styled(ch.to_string(), style));
        }
        spans.push(RatatuiSpan::raw(format!(
            " {} {}",
            entry.short_oid, entry.subject
        )));
        let mut line = Line::from(spans);
        if i == app.selected {
            line = line.style(app.theme.selection);
        }
        lines.push(line);
    }
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

fn draw_detail(frame: &mut Frame<'_>, area: Rect, app: &HistoryApp<'_>) {
    let block = Block::default().borders(Borders::ALL).title("detail");
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(entry) = app.current() {
        lines.push(Line::from(format!("commit {}", entry.oid.to_hex())).style(app.theme.heading));
        lines.push(Line::from(format!(
            "Author: {} <{}>",
            entry.author.name, entry.author.email
        )));
        lines.push(Line::from(format!(
            "Date:   {}",
            format_unix(entry.author.unix_seconds, entry.author.tz_offset_minutes)
        )));
        lines.push(Line::from(""));
        for body_line in entry.body.lines() {
            lines.push(Line::from(format!("    {body_line}")));
        }
        lines.push(Line::from(""));
        lines.push(Line::from("Changes:").style(app.theme.heading));
        if let Some(paths) = &entry.changed_paths {
            if paths.is_empty() {
                lines.push(Line::from("  (none)").style(app.theme.gutter));
            } else {
                for (path, kind) in paths {
                    lines.push(Line::from(format!("  {} {path}", kind.marker())));
                }
            }
        }
    } else {
        lines.push(Line::from("(no commit selected)").style(app.theme.gutter));
    }
    let paragraph = Paragraph::new(lines)
        .block(block)
        .scroll((app.detail_scroll, 0));
    frame.render_widget(paragraph, area);
}

/// Renders a Unix timestamp + tz offset as `YYYY-MM-DD HH:MM:SS +HHMM`.
/// Hand-rolled to mirror `tenzen-cli/src/commands/history.rs::format_time`.
fn format_unix(unix_seconds: i64, tz_offset_minutes: i32) -> String {
    let total_secs = unix_seconds + i64::from(tz_offset_minutes) * 60;
    let secs_per_day: i64 = 86_400;
    let days = total_secs.div_euclid(secs_per_day);
    let secs = total_secs.rem_euclid(secs_per_day);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let h = (secs / 3600) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mi = ((secs % 3600) / 60) as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let s = (secs % 60) as u32;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    #[allow(clippy::cast_sign_loss)]
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    #[allow(clippy::cast_possible_wrap)]
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    #[allow(clippy::cast_possible_truncation)]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    #[allow(clippy::cast_possible_truncation)]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + i64::from(m <= 2);
    let sign = if tz_offset_minutes < 0 { '-' } else { '+' };
    let abs = tz_offset_minutes.unsigned_abs();
    let off_h = abs / 60;
    let off_m = abs % 60;
    format!("{year:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02} {sign}{off_h:02}{off_m:02}")
}

/// Entry point for `tz history --ui`.
pub(crate) fn run(repo: &Repository) -> Result<()> {
    let mut app = HistoryApp::new(repo)?;
    let _ = run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{buf_text, key, key_char, make_repo, render, stage_commit};

    fn type_string(app: &mut HistoryApp<'_>, s: &str) {
        for c in s.chars() {
            app.handle_event(key_char(c));
        }
    }

    #[test]
    fn history_lists_commits_newest_first() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "a.txt", b"a", "first");
        let _ = stage_commit(&repo, "b.txt", b"b", "second");
        let third = stage_commit(&repo, "c.txt", b"c", "third");
        let app = HistoryApp::new(&repo).unwrap();
        assert_eq!(app.entries.len(), 3);
        assert_eq!(app.entries[0].oid, third);
        assert_eq!(app.entries[0].subject, "third");
    }

    #[test]
    fn history_j_advances_selection() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "a.txt", b"a", "first");
        let _ = stage_commit(&repo, "b.txt", b"b", "second");
        let mut app = HistoryApp::new(&repo).unwrap();
        assert_eq!(app.selected, 0);
        app.handle_event(key_char('j'));
        assert_eq!(app.selected, 1);
    }

    #[test]
    fn history_graph_renders_merge() {
        let (_tmp, repo) = make_repo();
        // base, feat branch, main edit, merge.
        let _ = stage_commit(&repo, "a.txt", b"a", "base");
        repo.create_branch("feat", None).unwrap();
        repo.switch_branch("feat").unwrap();
        let _ = stage_commit(&repo, "b.txt", b"b", "feat");
        repo.switch_branch("main").unwrap();
        let _ = stage_commit(&repo, "c.txt", b"c", "main");
        let _ = repo
            .merge("feat", &crate::screens::testing::identity(), false)
            .unwrap();
        let mut app = HistoryApp::new(&repo).unwrap();
        let buf = render(&mut app, 100, 30);
        let text = buf_text(&buf);
        // The graph gutter uses `*` characters; we expect at least one
        // pipe character to appear too (two lanes).
        assert!(text.contains('*'));
        assert!(text.contains('|'), "expected | in graph, got: {text}");
    }

    #[test]
    fn history_search_filters_by_subject() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "a.txt", b"a", "fix bug");
        let _ = stage_commit(&repo, "b.txt", b"b", "feat: add foo");
        let _ = stage_commit(&repo, "c.txt", b"c", "docs");
        let mut app = HistoryApp::new(&repo).unwrap();
        app.handle_event(key_char('/'));
        type_string(&mut app, "fix");
        // Should now show only the "fix bug" commit.
        assert_eq!(app.visible.len(), 1);
        let visible_subject = &app.entries[app.visible[0]].subject;
        assert_eq!(visible_subject, "fix bug");
    }

    #[test]
    fn history_search_by_oid_prefix() {
        let (_tmp, repo) = make_repo();
        let first = stage_commit(&repo, "a.txt", b"a", "first");
        let _ = stage_commit(&repo, "b.txt", b"b", "second");
        let mut app = HistoryApp::new(&repo).unwrap();
        app.handle_event(key_char('/'));
        let prefix = &first.to_hex()[..5];
        type_string(&mut app, prefix);
        // The first commit's full oid starts with this prefix.
        assert!(
            app.visible.iter().any(|&i| app.entries[i].oid == first),
            "expected to find {first} in {:?}",
            app.visible
        );
    }

    #[test]
    fn history_escape_closes_search() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "a.txt", b"a", "fix bug");
        let _ = stage_commit(&repo, "b.txt", b"b", "feat");
        let mut app = HistoryApp::new(&repo).unwrap();
        app.handle_event(key_char('/'));
        type_string(&mut app, "fix");
        assert_eq!(app.visible.len(), 1);
        app.handle_event(key(KeyCode::Esc));
        assert!(app.search.is_none());
        assert_eq!(app.visible.len(), 2);
    }
}
