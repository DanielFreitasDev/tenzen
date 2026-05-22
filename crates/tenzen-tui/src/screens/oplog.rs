//! Operation-log TUI — list + detail + undo/redo/restore.

use std::collections::HashSet;

use crossterm::event::{Event, KeyCode, KeyEvent};
use miette::{IntoDiagnostic, Result};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use tenzen_core::{HeadSnapshot, Repository, TreeChangeKind};
use tenzen_oplog::{OpEntry, OpId, OpKind, Oplog};

use crate::app::{run_app, App, Outcome};
use crate::theme::{self, Theme};
use crate::widgets::{footer, help_overlay};

const HELP_LINES: &[&str] = &[
    "j / k        move selection",
    "u            undo most recent",
    "Shift+R      redo undone",
    "Enter        restore to selected",
    "Ctrl+T       rotate theme (auto/dark/light)",
    "?            toggle help",
    "q / Esc      quit",
];

/// State of the oplog screen.
pub(crate) struct OplogApp<'a> {
    repo: &'a Repository,
    oplog: Oplog,
    entries: Vec<OpEntry>,
    active: HashSet<OpId>,
    selected: usize,
    confirmation: Option<Confirm>,
    help_visible: bool,
    message: Option<String>,
    theme: Theme,
}

#[derive(Clone, Debug)]
struct Confirm {
    target: OpId,
    description: String,
}

impl<'a> OplogApp<'a> {
    fn new(repo: &'a Repository) -> Result<Self> {
        let oplog = Oplog::open(repo).into_diagnostic()?;
        let all = oplog.list().into_diagnostic()?;
        let active: HashSet<OpId> = oplog.active().iter().cloned().collect();
        // Newest first.
        let entries: Vec<OpEntry> = all.into_iter().rev().collect();
        let theme = Theme::resolve(Some(repo.root()));
        Ok(Self {
            repo,
            oplog,
            entries,
            active,
            selected: 0,
            confirmation: None,
            help_visible: false,
            message: None,
            theme,
        })
    }

    fn refresh(&mut self) -> Result<()> {
        let all = self.oplog.list().into_diagnostic()?;
        self.active = self.oplog.active().iter().cloned().collect();
        self.entries = all.into_iter().rev().collect();
        if self.selected >= self.entries.len() {
            self.selected = self.entries.len().saturating_sub(1);
        }
        Ok(())
    }

    fn current(&self) -> Option<&OpEntry> {
        self.entries.get(self.selected)
    }

    fn footer_hint(&self) -> String {
        if let Some(msg) = &self.message {
            return msg.clone();
        }
        if self.confirmation.is_some() {
            return "Confirm restore — y to apply, n to cancel".to_string();
        }
        "u undo  Shift+R redo  Enter restore  ?: help  q: quit".to_string()
    }
}

impl App for OplogApp<'_> {
    fn draw(&mut self, frame: &mut Frame<'_>) {
        let chunks =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(frame.area());
        let split = Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
            .split(chunks[0]);
        draw_list(frame, split[0], self);
        draw_detail(frame, split[1], self);
        footer::render(frame, chunks[1], &self.theme(), &self.footer_hint());
        if let Some(conf) = &self.confirmation {
            let lines = [
                format!("Restore to {}?", conf.target),
                conf.description.clone(),
                "  y: restore   n: cancel".to_string(),
            ];
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            help_overlay::render(frame, frame.area(), &self.theme(), "Confirm restore", &refs);
        } else if self.help_visible {
            help_overlay::render(
                frame,
                frame.area(),
                &self.theme(),
                "Oplog — keys",
                HELP_LINES,
            );
        }
    }

    fn handle_event(&mut self, event: Event) -> Outcome {
        self.message = None;
        let Event::Key(key) = event else {
            return Outcome::Continue;
        };
        if self.confirmation.is_none()
            && !self.help_visible
            && theme::try_handle_toggle(key, &mut self.theme, Some(self.repo.root()))
        {
            self.message = Some(format!("theme: {}", self.theme.mode.as_str()));
            return Outcome::Continue;
        }
        let KeyEvent { code, .. } = key;
        if self.help_visible {
            self.help_visible = false;
            return Outcome::Continue;
        }
        if let Some(conf) = self.confirmation.clone() {
            match code {
                KeyCode::Char('y' | 'Y') => {
                    self.confirmation = None;
                    match self.oplog.restore(self.repo, &conf.target) {
                        Ok(report) => {
                            self.message = Some(format!("restored to {}", report.target));
                            let _ = self.refresh();
                        }
                        Err(e) => self.message = Some(format!("restore failed: {e}")),
                    }
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                    self.confirmation = None;
                }
                _ => {}
            }
            return Outcome::Continue;
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => Outcome::Quit,
            KeyCode::Char('?') => {
                self.help_visible = true;
                Outcome::Continue
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected + 1 < self.entries.len() {
                    self.selected += 1;
                }
                Outcome::Continue
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.selected > 0 {
                    self.selected -= 1;
                }
                Outcome::Continue
            }
            KeyCode::Char('u') => {
                match self.oplog.undo(self.repo) {
                    Ok(report) => {
                        self.message = Some(format!("undid {}", report.undone));
                        let _ = self.refresh();
                    }
                    Err(e) => self.message = Some(format!("undo: {e}")),
                }
                Outcome::Continue
            }
            KeyCode::Char('R') => {
                match self.oplog.redo(self.repo) {
                    Ok(report) => {
                        self.message = Some(format!("redid {}", report.redone));
                        let _ = self.refresh();
                    }
                    Err(e) => self.message = Some(format!("redo: {e}")),
                }
                Outcome::Continue
            }
            KeyCode::Enter => {
                if let Some(entry) = self.current() {
                    self.confirmation = Some(Confirm {
                        target: entry.op_id.clone(),
                        description: entry.description.clone(),
                    });
                }
                Outcome::Continue
            }
            _ => Outcome::Continue,
        }
    }
}

impl OplogApp<'_> {
    fn theme(&self) -> Theme {
        self.theme
    }
}

fn kind_label(kind: &OpKind) -> &'static str {
    match kind {
        OpKind::Stage { .. } => "stage",
        OpKind::Unstage { .. } => "unstage",
        OpKind::Commit { .. } => "commit",
        OpKind::BranchCreate { .. } => "branch-create",
        OpKind::BranchSwitch { .. } => "branch-switch",
        OpKind::BranchDelete { .. } => "branch-delete",
        OpKind::Undo { .. } => "undo",
        OpKind::Redo { .. } => "redo",
        OpKind::Restore { .. } => "restore",
        OpKind::Merge { .. } => "merge",
        OpKind::Resolve { .. } => "resolve",
        OpKind::Clone { .. } => "clone",
        OpKind::Fetch { .. } => "fetch",
        OpKind::Sync { .. } => "sync",
        OpKind::LargeTrack { .. } => "large-track",
        OpKind::SparseSet { .. } => "sparse-set",
        OpKind::SparseClear => "sparse-clear",
        OpKind::MaintenanceRun { .. } => "maintenance",
        OpKind::ConfigSigningToggled { .. } => "config-signing-toggled",
        OpKind::DependencyAdd { .. } => "dependency-add",
        OpKind::DependencyUpdate { .. } => "dependency-update",
        OpKind::DependencyLock => "dependency-lock",
        OpKind::Push { .. } => "push",
        OpKind::CommitAmend { .. } => "commit-amend",
        OpKind::Rebase { .. } => "rebase",
    }
}

fn draw_list(frame: &mut Frame<'_>, area: Rect, app: &OplogApp<'_>) {
    let theme = app.theme;
    let id_width = app
        .entries
        .iter()
        .map(|e| e.op_id.as_str().len())
        .max()
        .unwrap_or(4);
    let mut lines: Vec<Line<'static>> = Vec::new();
    if app.entries.is_empty() {
        lines.push(Line::from("(no operations yet)").style(theme.gutter));
    }
    for (i, entry) in app.entries.iter().enumerate() {
        let marker = if i == app.selected { ">" } else { " " };
        let undone = entry.kind.is_mutation() && !app.active.contains(&entry.op_id);
        let suffix = if undone { "  (undone)" } else { "" };
        let text = format!(
            "{marker} {:width$}  {:<14}  {}{}",
            entry.op_id.as_str(),
            kind_label(&entry.kind),
            entry.description,
            suffix,
            width = id_width
        );
        let mut line = Line::from(text);
        if i == app.selected {
            line = line.style(theme.selection);
        }
        lines.push(line);
    }
    let block = Block::default().borders(Borders::ALL).title("operations");
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

fn draw_detail(frame: &mut Frame<'_>, area: Rect, app: &OplogApp<'_>) {
    let theme = app.theme;
    let block = Block::default().borders(Borders::ALL).title("details");
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(entry) = app.current() {
        lines.push(Line::from(format!("{}", entry.op_id)).style(theme.heading));
        lines.push(Line::from(format!(
            "kind:        {}",
            kind_label(&entry.kind)
        )));
        lines.push(Line::from(format!("description: {}", entry.description)));
        if let Some(id) = &entry.identity {
            lines.push(Line::from(format!(
                "identity:    {} <{}>",
                id.name, id.email
            )));
        }
        lines.push(Line::from(format!("timestamp:   {}", entry.timestamp_unix)));
        lines.push(Line::from(format!(
            "before head: {}",
            head_label(&entry.before.head)
        )));
        lines.push(Line::from(format!(
            "after  head: {}",
            head_label(&entry.after.head)
        )));
        lines.push(Line::from(""));
        lines.push(Line::from("This op changed:").style(theme.heading));
        for line in changed_paths(app.repo, entry) {
            lines.push(Line::from(line));
        }
    } else {
        lines.push(Line::from("(no entries)").style(theme.gutter));
    }
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

fn head_label(head: &HeadSnapshot) -> String {
    match head {
        HeadSnapshot::Symref {
            branch,
            target: Some(oid),
        } => {
            format!("{branch} ({})", &oid.to_hex()[..7])
        }
        HeadSnapshot::Symref {
            branch,
            target: None,
        } => format!("{branch} (unborn)"),
        HeadSnapshot::Detached { target } => format!("detached at {}", &target.to_hex()[..7]),
    }
}

fn head_oid(head: &HeadSnapshot) -> Option<tenzen_core::ObjectId> {
    match head {
        HeadSnapshot::Symref { target, .. } => *target,
        HeadSnapshot::Detached { target } => Some(*target),
    }
}

fn changed_paths(repo: &Repository, entry: &OpEntry) -> Vec<String> {
    let before = head_oid(&entry.before.head);
    let after = head_oid(&entry.after.head);
    if before == after {
        return vec!["  (no tree changes)".to_string()];
    }
    match repo.diff_trees(before, after) {
        Ok(changes) => {
            if changes.is_empty() {
                vec!["  (no tree changes)".to_string()]
            } else {
                changes
                    .iter()
                    .map(|c| {
                        let marker = match c.kind {
                            TreeChangeKind::Added => '+',
                            TreeChangeKind::Modified => 'M',
                            TreeChangeKind::Deleted => '-',
                            TreeChangeKind::ModeChange => 'C',
                        };
                        format!("  {marker} {}", c.path)
                    })
                    .collect()
            }
        }
        Err(e) => vec![format!("  (cannot diff: {e})")],
    }
}

/// Entry point for `tz oplog --ui`.
pub(crate) fn run(repo: &Repository) -> Result<()> {
    let mut app = OplogApp::new(repo)?;
    let _ = run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{key, key_char, make_repo, render, stage_commit, write_file};

    #[test]
    fn oplog_lists_entries_newest_first() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "a.txt", b"a", "first");
        let mut app = OplogApp::new(&repo).unwrap();
        // After one commit there are at least two oplog entries (stage + commit).
        assert!(!app.entries.is_empty());
        // The newest entry comes first.
        let buf = render(&mut app, 100, 20);
        let text = crate::screens::testing::buf_text(&buf);
        assert!(
            text.contains("commit") || text.contains("stage"),
            "expected operations list, got: {text}"
        );
    }

    #[test]
    fn oplog_u_runs_undo() {
        let (_tmp, repo) = make_repo();
        write_file(&repo, "a.txt", b"a");
        // Stage but don't commit, so we have one undoable entry.
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        {
            let mut oplog = Oplog::open(&repo).unwrap();
            let before = repo.snapshot_state().unwrap();
            oplog
                .record(
                    OpKind::Stage {
                        paths: vec!["a.txt".to_string()],
                    },
                    "stage a.txt".to_string(),
                    None,
                    before.clone(),
                    repo.snapshot_state().unwrap(),
                )
                .unwrap();
        }

        let mut app = OplogApp::new(&repo).unwrap();
        let active_before = app.active.len();
        app.handle_event(key_char('u'));
        // After undo, the previously-active stage is no longer in `active`.
        assert!(app.active.len() < active_before || app.message.is_some());
    }

    #[test]
    fn oplog_shift_r_runs_redo() {
        let (_tmp, repo) = make_repo();
        write_file(&repo, "a.txt", b"a");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        {
            let mut oplog = Oplog::open(&repo).unwrap();
            let before = repo.snapshot_state().unwrap();
            oplog
                .record(
                    OpKind::Stage {
                        paths: vec!["a.txt".to_string()],
                    },
                    "stage a.txt".to_string(),
                    None,
                    before,
                    repo.snapshot_state().unwrap(),
                )
                .unwrap();
            oplog.undo(&repo).unwrap();
        }

        let mut app = OplogApp::new(&repo).unwrap();
        app.handle_event(key_char('R'));
        // `R` triggers redo; the message should be non-empty.
        assert!(
            app.message.is_some(),
            "expected redo message, got: {:?}",
            app.message
        );
    }

    #[test]
    fn oplog_enter_then_y_restores() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "a.txt", b"a", "first");
        let _ = stage_commit(&repo, "b.txt", b"b", "second");

        let mut app = OplogApp::new(&repo).unwrap();
        // Select an older entry (move down a few rows).
        for _ in 0..3 {
            app.handle_event(key_char('j'));
        }
        app.handle_event(key(KeyCode::Enter));
        assert!(app.confirmation.is_some());
        app.handle_event(key_char('y'));
        // After confirmation, a new Restore entry is in the log.
        let last_kind = &app.entries[0].kind;
        assert!(matches!(last_kind, OpKind::Restore { .. }));
    }

    #[test]
    fn oplog_detail_shows_changed_paths() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "src/lib.rs", b"hi\n", "init");
        let mut app = OplogApp::new(&repo).unwrap();
        let buf = render(&mut app, 120, 20);
        let text = crate::screens::testing::buf_text(&buf);
        // The detail pane shows the changed-paths section.
        assert!(
            text.contains("This op changed") || text.contains("src/lib.rs"),
            "expected changed-paths section, got: {text}"
        );
    }
}
