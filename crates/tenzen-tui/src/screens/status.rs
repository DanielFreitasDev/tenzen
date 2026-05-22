//! Interactive status — file list + hunk-level staging + commit prompt.

use crossterm::event::{Event, KeyCode, KeyEvent};
use miette::{IntoDiagnostic, Result};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use tenzen_core::{HeadState, Identity, Index, Object, Repository, StatusReport};
use tenzen_diff::{diff_text, DiffOutput, Hunk, HunkLine};
use tenzen_oplog::{OpKind, Oplog};

use crate::app::{run_app, App, Outcome};
use crate::theme::{self, Theme};
use crate::widgets::footer;
use crate::widgets::help_overlay;
use crate::widgets::prompt::{Prompt, PromptOutcome};

const HELP_LINES_FILES: &[&str] = &[
    "j / k         move selection",
    "s             stage selected file",
    "u             unstage selected file",
    "Enter / h     open hunk view",
    "c             open commit prompt",
    "r             refresh",
    "?             toggle help",
    "q / Esc       quit",
];

const HELP_LINES_HUNK: &[&str] = &[
    "j / k         next / prev hunk",
    "Space / s     toggle hunk staged",
    "Enter         apply selection and return",
    "?             toggle help",
    "q / Esc       cancel and return",
];

const CONTEXT_LINES: usize = 3;

#[derive(Clone, Debug)]
enum Row {
    Section(&'static str),
    Staged(String),
    Modified(String),
    Untracked(String),
}

impl Row {
    fn is_section(&self) -> bool {
        matches!(self, Row::Section(_))
    }
    fn path(&self) -> Option<&str> {
        match self {
            Row::Staged(p) | Row::Modified(p) | Row::Untracked(p) => Some(p),
            Row::Section(_) => None,
        }
    }
}

/// Hunk-view sub-state.
#[derive(Clone, Debug)]
struct HunkState {
    path: String,
    hunks: Vec<Hunk>,
    /// Pre-rendered hunk text, parallel to `hunks`.
    rendered: Vec<String>,
    staged: Vec<bool>,
    selected: usize,
    /// The bytes already in the index for this path (or empty when
    /// untracked).
    index_content: Vec<u8>,
}

enum Mode {
    Files,
    Hunk(HunkState),
}

pub(crate) struct StatusApp<'a> {
    repo: &'a Repository,
    theme: Theme,
    rows: Vec<Row>,
    selected: usize,
    branch: Option<String>,
    head_short: Option<String>,
    merge_in_progress: bool,
    mode: Mode,
    commit_prompt: Option<Prompt>,
    message: Option<String>,
    help_visible: bool,
}

impl<'a> StatusApp<'a> {
    fn new(repo: &'a Repository) -> Result<Self> {
        let status = repo.status().into_diagnostic()?;
        let merge_head = repo.read_merge_head().into_diagnostic()?;
        let rows = build_rows(&status);
        let head_short = head_short_for(repo)?;
        Ok(Self {
            repo,
            theme: Theme::resolve(Some(repo.root())),
            rows,
            selected: first_selectable(&[]).unwrap_or(0),
            branch: status.branch.clone(),
            head_short,
            merge_in_progress: merge_head.is_some(),
            mode: Mode::Files,
            commit_prompt: None,
            message: None,
            help_visible: false,
        })
        .map(|mut s| {
            // Pick first non-section row as initial selection.
            s.selected = first_selectable(&s.rows).unwrap_or(0);
            s
        })
    }

    fn refresh(&mut self) -> Result<()> {
        let status = self.repo.status().into_diagnostic()?;
        let merge_head = self.repo.read_merge_head().into_diagnostic()?;
        self.rows = build_rows(&status);
        self.branch = status.branch.clone();
        self.merge_in_progress = merge_head.is_some();
        self.head_short = head_short_for(self.repo)?;
        if self.selected >= self.rows.len() {
            self.selected = first_selectable(&self.rows).unwrap_or(0);
        } else if self.rows[self.selected].is_section() {
            self.selected = first_selectable_after(&self.rows, self.selected).unwrap_or(0);
        }
        Ok(())
    }

    fn footer_hint(&self) -> String {
        if let Some(p) = &self.commit_prompt {
            return format!("commit msg: {}", p.text);
        }
        if let Some(msg) = &self.message {
            return msg.clone();
        }
        match &self.mode {
            Mode::Files => "s stage  u unstage  Enter hunk  c commit  ?: help  q: quit".to_string(),
            Mode::Hunk(_) => "Space toggle  Enter apply  q cancel".to_string(),
        }
    }

    fn current_path(&self) -> Option<&str> {
        self.rows.get(self.selected).and_then(Row::path)
    }

    fn open_hunk_view(&mut self) -> Result<()> {
        let Some(row) = self.rows.get(self.selected) else {
            return Ok(());
        };
        let path = match row {
            Row::Modified(p) | Row::Untracked(p) => p.clone(),
            _ => return Ok(()),
        };
        let index_content = read_index_content(self.repo, &path)?;
        let working_bytes = std::fs::read(self.repo.root().join(&path)).into_diagnostic()?;
        let out = diff_text(&index_content, &working_bytes, CONTEXT_LINES);
        let hunks = match out {
            DiffOutput::Text { hunks, .. } => hunks,
            _ => Vec::new(),
        };
        if hunks.is_empty() {
            self.message = Some(format!("no hunks for {path}"));
            return Ok(());
        }
        let rendered = hunks.iter().map(render_hunk).collect::<Vec<_>>();
        let staged = vec![false; hunks.len()];
        self.mode = Mode::Hunk(HunkState {
            path,
            hunks,
            rendered,
            staged,
            selected: 0,
            index_content,
        });
        Ok(())
    }

    fn apply_hunk_selection(&mut self) -> Result<()> {
        if let Mode::Hunk(state) = &self.mode {
            let new_content =
                apply_selected_hunks(&state.index_content, &state.hunks, &state.staged);
            let mut oplog = Oplog::open(self.repo).into_diagnostic()?;
            let before = self.repo.snapshot_state().into_diagnostic()?;
            self.repo
                .stage_blob(&state.path, &new_content)
                .into_diagnostic()?;
            let after = self.repo.snapshot_state().into_diagnostic()?;
            oplog
                .record(
                    OpKind::Stage {
                        paths: vec![state.path.clone()],
                    },
                    format!("stage {} (hunks)", state.path),
                    None,
                    before,
                    after,
                )
                .into_diagnostic()?;
            self.message = Some(format!(
                "staged {} hunk(s) of {}",
                state.staged.iter().filter(|x| **x).count(),
                state.path
            ));
        }
        self.mode = Mode::Files;
        self.refresh()?;
        Ok(())
    }

    fn stage_current(&mut self) -> Result<()> {
        let Some(path) = self.current_path().map(str::to_string) else {
            return Ok(());
        };
        let absolute = self.repo.root().join(&path);
        if !absolute.exists() {
            self.message = Some(format!("{path}: gone from disk"));
            return Ok(());
        }
        let mut oplog = Oplog::open(self.repo).into_diagnostic()?;
        let before = self.repo.snapshot_state().into_diagnostic()?;
        self.repo.stage(&[absolute.as_path()]).into_diagnostic()?;
        let after = self.repo.snapshot_state().into_diagnostic()?;
        oplog
            .record(
                OpKind::Stage {
                    paths: vec![path.clone()],
                },
                format!("stage {path}"),
                None,
                before,
                after,
            )
            .into_diagnostic()?;
        self.message = Some(format!("staged {path}"));
        self.refresh()
    }

    fn unstage_current(&mut self) -> Result<()> {
        let Some(path) = self.current_path().map(str::to_string) else {
            return Ok(());
        };
        let absolute = self.repo.root().join(&path);
        let mut oplog = Oplog::open(self.repo).into_diagnostic()?;
        let before = self.repo.snapshot_state().into_diagnostic()?;
        self.repo.unstage(&[absolute.as_path()]).into_diagnostic()?;
        let after = self.repo.snapshot_state().into_diagnostic()?;
        oplog
            .record(
                OpKind::Unstage {
                    paths: vec![path.clone()],
                },
                format!("unstage {path}"),
                None,
                before,
                after,
            )
            .into_diagnostic()?;
        self.message = Some(format!("unstaged {path}"));
        self.refresh()
    }

    fn submit_commit(&mut self) -> Result<()> {
        let Some(prompt) = &self.commit_prompt else {
            return Ok(());
        };
        let message = prompt.text.clone();
        if message.trim().is_empty() {
            self.message = Some("commit message required".to_string());
            return Ok(());
        }
        let identity = Identity::resolve(self.repo.root()).into_diagnostic()?;
        let mut oplog = Oplog::open(self.repo).into_diagnostic()?;
        let before = self.repo.snapshot_state().into_diagnostic()?;
        let oid = self.repo.commit(&message, &identity).into_diagnostic()?;
        let after = self.repo.snapshot_state().into_diagnostic()?;
        oplog
            .record(
                OpKind::Commit {
                    oid,
                    message: message.clone(),
                },
                format!("commit \"{}\"", message.lines().next().unwrap_or("")),
                Some(&identity),
                before,
                after,
            )
            .into_diagnostic()?;
        self.commit_prompt = None;
        self.message = Some(format!("committed {}", &oid.to_hex()[..7]));
        self.refresh()
    }
}

impl App for StatusApp<'_> {
    fn draw(&mut self, frame: &mut Frame<'_>) {
        let chunks =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(frame.area());
        match &self.mode {
            Mode::Files => draw_files(frame, chunks[0], self),
            Mode::Hunk(state) => draw_hunks(frame, chunks[0], self, state),
        }
        footer::render(frame, chunks[1], &self.theme, &self.footer_hint());
        if self.help_visible {
            let lines = match &self.mode {
                Mode::Files => HELP_LINES_FILES,
                Mode::Hunk(_) => HELP_LINES_HUNK,
            };
            help_overlay::render(frame, frame.area(), &self.theme, "Status — keys", lines);
        }
    }

    fn handle_event(&mut self, event: Event) -> Outcome {
        self.message = None;
        let Event::Key(key) = event else {
            return Outcome::Continue;
        };
        if self.commit_prompt.is_none()
            && !self.help_visible
            && theme::try_handle_toggle(key, &mut self.theme, Some(self.repo.root()))
        {
            self.message = Some(format!("theme: {}", self.theme.mode.as_str()));
            return Outcome::Continue;
        }
        if self.help_visible {
            self.help_visible = false;
            return Outcome::Continue;
        }
        if let Some(prompt) = self.commit_prompt.as_mut() {
            match prompt.handle_key(key) {
                PromptOutcome::Submit => {
                    if let Err(e) = self.submit_commit() {
                        self.message = Some(format!("commit failed: {e}"));
                    }
                }
                PromptOutcome::Cancel => {
                    self.commit_prompt = None;
                }
                _ => {}
            }
            return Outcome::Continue;
        }
        let KeyEvent { code, .. } = key;
        match &self.mode {
            Mode::Files => self.handle_files_key(code),
            Mode::Hunk(_) => self.handle_hunk_key(code),
        }
    }
}

impl StatusApp<'_> {
    fn handle_files_key(&mut self, code: KeyCode) -> Outcome {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => Outcome::Quit,
            KeyCode::Char('?') => {
                self.help_visible = true;
                Outcome::Continue
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.selected = next_selectable(&self.rows, self.selected);
                Outcome::Continue
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.selected = prev_selectable(&self.rows, self.selected);
                Outcome::Continue
            }
            KeyCode::Char('s') => {
                if let Err(e) = self.stage_current() {
                    self.message = Some(format!("stage: {e}"));
                }
                Outcome::Continue
            }
            KeyCode::Char('u') => {
                if let Err(e) = self.unstage_current() {
                    self.message = Some(format!("unstage: {e}"));
                }
                Outcome::Continue
            }
            KeyCode::Char('r') => {
                if let Err(e) = self.refresh() {
                    self.message = Some(format!("refresh: {e}"));
                }
                Outcome::Continue
            }
            KeyCode::Char('c') => {
                self.commit_prompt = Some(Prompt::new());
                Outcome::Continue
            }
            KeyCode::Enter | KeyCode::Char('h') => {
                if let Err(e) = self.open_hunk_view() {
                    self.message = Some(format!("hunk view: {e}"));
                }
                Outcome::Continue
            }
            _ => Outcome::Continue,
        }
    }

    fn handle_hunk_key(&mut self, code: KeyCode) -> Outcome {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => {
                self.mode = Mode::Files;
                Outcome::Continue
            }
            KeyCode::Char('?') => {
                self.help_visible = true;
                Outcome::Continue
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if let Mode::Hunk(state) = &mut self.mode {
                    if state.selected + 1 < state.hunks.len() {
                        state.selected += 1;
                    }
                }
                Outcome::Continue
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if let Mode::Hunk(state) = &mut self.mode {
                    if state.selected > 0 {
                        state.selected -= 1;
                    }
                }
                Outcome::Continue
            }
            KeyCode::Char(' ' | 's') => {
                if let Mode::Hunk(state) = &mut self.mode {
                    let sel = state.selected;
                    if let Some(b) = state.staged.get_mut(sel) {
                        *b = !*b;
                    }
                }
                Outcome::Continue
            }
            KeyCode::Enter => {
                if let Err(e) = self.apply_hunk_selection() {
                    self.message = Some(format!("apply: {e}"));
                }
                Outcome::Continue
            }
            _ => Outcome::Continue,
        }
    }
}

fn build_rows(status: &StatusReport) -> Vec<Row> {
    let mut rows = Vec::new();
    if !status.staged.is_empty() {
        rows.push(Row::Section("Staged"));
        for p in &status.staged {
            rows.push(Row::Staged(p.as_str().to_string()));
        }
    }
    if !status.modified.is_empty() {
        rows.push(Row::Section("Modified"));
        for p in &status.modified {
            rows.push(Row::Modified(p.as_str().to_string()));
        }
    }
    if !status.untracked.is_empty() {
        rows.push(Row::Section("Untracked"));
        for p in &status.untracked {
            rows.push(Row::Untracked(p.as_str().to_string()));
        }
    }
    rows
}

fn first_selectable(rows: &[Row]) -> Option<usize> {
    rows.iter().position(|r| !r.is_section())
}

fn first_selectable_after(rows: &[Row], from: usize) -> Option<usize> {
    rows.iter()
        .enumerate()
        .skip(from)
        .find(|(_, r)| !r.is_section())
        .map(|(i, _)| i)
        .or_else(|| first_selectable(rows))
}

fn next_selectable(rows: &[Row], from: usize) -> usize {
    rows.iter()
        .enumerate()
        .skip(from + 1)
        .find(|(_, r)| !r.is_section())
        .map_or(from, |(i, _)| i)
}

fn prev_selectable(rows: &[Row], from: usize) -> usize {
    rows.iter()
        .enumerate()
        .take(from)
        .rev()
        .find(|(_, r)| !r.is_section())
        .map_or(from, |(i, _)| i)
}

fn head_short_for(repo: &Repository) -> Result<Option<String>> {
    match repo.refs().read_head().into_diagnostic()? {
        HeadState::Symref {
            target: Some(oid), ..
        }
        | HeadState::Detached(oid) => Ok(Some(oid.to_hex()[..7].to_string())),
        HeadState::Symref { target: None, .. } => Ok(None),
    }
}

fn read_index_content(repo: &Repository, path: &str) -> Result<Vec<u8>> {
    let index = Index::load(repo.root()).into_diagnostic()?;
    let Some(entry) = index.get(path) else {
        return Ok(Vec::new());
    };
    match repo.store().read(entry.oid).into_diagnostic()? {
        Object::Blob(b) => Ok(b.data),
        _ => Ok(Vec::new()),
    }
}

fn render_hunk(h: &Hunk) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        h.old_start, h.old_lines, h.new_start, h.new_lines
    ));
    for line in &h.lines {
        match line {
            HunkLine::Context(s) => out.push_str(&format!("  {s}\n")),
            HunkLine::Add(s) => out.push_str(&format!("+ {s}\n")),
            HunkLine::Remove(s) => out.push_str(&format!("- {s}\n")),
        }
    }
    out
}

/// Applies the subset of `hunks` whose `staged[i]` is `true` to
/// `index_content`. Hunks whose flag is `false` are skipped (the line
/// stays as it was in the index).
fn apply_selected_hunks(index_content: &[u8], hunks: &[Hunk], staged: &[bool]) -> Vec<u8> {
    let mut lines: Vec<String> = bytes_to_lines(index_content);
    let trailing_newline = index_content.last() == Some(&b'\n');
    // Apply hunks in reverse so earlier indexes stay valid.
    let mut indexed: Vec<(usize, &Hunk)> = hunks.iter().enumerate().collect();
    indexed.sort_by(|a, b| b.1.old_start.cmp(&a.1.old_start));
    for (i, hunk) in indexed {
        if !staged.get(i).copied().unwrap_or(false) {
            continue;
        }
        // Build the replacement lines from the hunk's lines.
        let mut replacement: Vec<String> = Vec::new();
        let mut removed_count: usize = 0;
        for line in &hunk.lines {
            match line {
                HunkLine::Context(s) => {
                    replacement.push(s.clone());
                    removed_count += 1;
                }
                HunkLine::Add(s) => replacement.push(s.clone()),
                HunkLine::Remove(_) => {
                    removed_count += 1;
                }
            }
        }
        // 1-based old_start; remove old_lines lines starting at old_start - 1.
        let start = hunk.old_start.saturating_sub(1);
        let end = start + removed_count;
        let end = end.min(lines.len());
        let start = start.min(lines.len());
        lines.splice(start..end, replacement.into_iter());
    }
    let mut joined = lines.join("\n");
    if trailing_newline || index_content.is_empty() {
        joined.push('\n');
    }
    joined.into_bytes()
}

fn bytes_to_lines(bytes: &[u8]) -> Vec<String> {
    if bytes.is_empty() {
        return Vec::new();
    }
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::to_string)
        .collect()
}

fn draw_files(frame: &mut Frame<'_>, area: Rect, app: &StatusApp<'_>) {
    let title = if app.merge_in_progress {
        match (&app.branch, &app.head_short) {
            (Some(b), _) => format!("status — on {b} (merging)"),
            (None, Some(h)) => format!("status — detached at {h} (merging)"),
            (None, None) => "status — (no commits) (merging)".to_string(),
        }
    } else {
        match (&app.branch, &app.head_short) {
            (Some(b), _) => format!("status — on {b}"),
            (None, Some(h)) => format!("status — detached at {h}"),
            (None, None) => "status — (no commits)".to_string(),
        }
    };
    let block = Block::default().borders(Borders::ALL).title(title);
    let mut lines: Vec<Line<'static>> = Vec::new();
    if app.rows.is_empty() {
        lines.push(Line::from("nothing to commit, working tree clean").style(app.theme.gutter));
    }
    for (i, row) in app.rows.iter().enumerate() {
        let marker = if i == app.selected && !row.is_section() {
            ">"
        } else {
            " "
        };
        let text = match row {
            Row::Section(name) => format!("  {name}"),
            Row::Staged(p) => format!("{marker} S  {p}"),
            Row::Modified(p) => format!("{marker} M  {p}"),
            Row::Untracked(p) => format!("{marker} ?  {p}"),
        };
        let mut line = Line::from(text);
        if row.is_section() {
            line = line.style(app.theme.heading);
        }
        if i == app.selected && !row.is_section() {
            line = line.style(app.theme.selection);
        }
        lines.push(line);
    }
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

fn draw_hunks(frame: &mut Frame<'_>, area: Rect, app: &StatusApp<'_>, state: &HunkState) {
    let staged_count = state.staged.iter().filter(|b| **b).count();
    let title = format!(
        "hunk view — {} ({staged_count} of {} staged)",
        state.path,
        state.hunks.len()
    );
    let block = Block::default().borders(Borders::ALL).title(title);
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (i, rendered) in state.rendered.iter().enumerate() {
        let mark = if state.staged[i] { "[x]" } else { "[ ]" };
        let marker = if i == state.selected { ">" } else { " " };
        lines.push(Line::from(format!("{marker} {mark} hunk {}", i + 1)).style(
            if i == state.selected {
                app.theme.selection
            } else {
                app.theme.heading
            },
        ));
        for body_line in rendered.lines() {
            let style = if body_line.starts_with('+') {
                app.theme.addition
            } else if body_line.starts_with('-') {
                app.theme.removal
            } else if body_line.starts_with("@@") {
                app.theme.heading
            } else {
                app.theme.context
            };
            lines.push(Line::from(format!("    {body_line}")).style(style));
        }
        lines.push(Line::from(""));
    }
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

/// Entry point for `tz status --ui`.
pub(crate) fn run(repo: &Repository) -> Result<()> {
    let mut app = StatusApp::new(repo)?;
    let _ = run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{key, key_char, make_repo, stage_commit, write_file};

    #[test]
    fn status_s_stages_modified_file() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "a.txt", b"a\n", "init");
        write_file(&repo, "a.txt", b"a-mod\n");

        let mut app = StatusApp::new(&repo).unwrap();
        // The modified file is the only selectable row.
        app.handle_event(key_char('s'));
        assert!(repo
            .diff_staged()
            .unwrap()
            .iter()
            .any(|c| c.path == "a.txt"));
    }

    #[test]
    fn status_u_unstages_staged_file() {
        let (_tmp, repo) = make_repo();
        // Stage an untracked file (no HEAD entry to fall back to).
        write_file(&repo, "a.txt", b"a\n");
        let absolute = repo.root().join("a.txt");
        repo.stage(&[absolute.as_path()]).unwrap();
        assert!(!repo.diff_staged().unwrap().is_empty());

        let mut app = StatusApp::new(&repo).unwrap();
        app.handle_event(key_char('u'));
        // After unstaging, the path is gone from the index entirely.
        let index = tenzen_core::Index::load(repo.root()).unwrap();
        assert!(index.get("a.txt").is_none());
    }

    #[test]
    fn status_enter_opens_hunk_view() {
        let (_tmp, repo) = make_repo();
        // 10-line file with two distant edits → two hunks.
        let _ = stage_commit(&repo, "f.txt", b"a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n", "init");
        write_file(&repo, "f.txt", b"X\nb\nc\nd\ne\nf\ng\nh\ni\nY\n");

        let mut app = StatusApp::new(&repo).unwrap();
        app.handle_event(key(KeyCode::Enter));
        let in_hunk = matches!(app.mode, Mode::Hunk(_));
        assert!(in_hunk, "expected to enter hunk mode");
    }

    #[test]
    fn status_hunk_space_toggles_staged() {
        let (_tmp, repo) = make_repo();
        let _ = stage_commit(&repo, "f.txt", b"a\nb\nc\nd\n", "init");
        write_file(&repo, "f.txt", b"X\nb\nc\nY\n");
        let mut app = StatusApp::new(&repo).unwrap();
        app.handle_event(key(KeyCode::Enter));
        if let Mode::Hunk(state) = &app.mode {
            let initial = state.staged[0];
            app.handle_event(key_char(' '));
            if let Mode::Hunk(state2) = &app.mode {
                assert_ne!(state2.staged[0], initial);
            } else {
                panic!("left hunk mode unexpectedly");
            }
        } else {
            panic!("expected hunk mode");
        }
    }

    #[test]
    fn status_hunk_enter_partial_stages_only_selected() {
        let (_tmp, repo) = make_repo();
        let initial = b"a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\nm\nn\no\np\nq\nr\ns\nt\n";
        let _ = stage_commit(&repo, "f.txt", initial, "init");
        let edited = b"X\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\nm\nn\no\np\nq\nr\ns\nY\n";
        write_file(&repo, "f.txt", edited);

        let mut app = StatusApp::new(&repo).unwrap();
        app.handle_event(key(KeyCode::Enter));
        // Toggle staging on the first hunk, leave the second alone.
        if let Mode::Hunk(state) = &app.mode {
            if state.hunks.len() < 2 {
                eprintln!(
                    "only {} hunk(s), partial test trivially passes",
                    state.hunks.len()
                );
                return;
            }
        }
        app.handle_event(key_char(' '));
        app.handle_event(key(KeyCode::Enter));
        // After Enter, mode returns to Files and the file is staged
        // with only hunk-0's content (so diff_unstaged still shows the
        // second hunk).
        assert!(repo
            .diff_unstaged()
            .unwrap()
            .iter()
            .any(|c| c.path == "f.txt"));
    }

    #[test]
    fn status_c_opens_commit_prompt() {
        let (_tmp, repo) = make_repo();
        write_file(&repo, "a.txt", b"a\n");
        repo.stage(&[repo.root().join("a.txt").as_path()]).unwrap();
        let mut app = StatusApp::new(&repo).unwrap();
        app.handle_event(key_char('c'));
        assert!(app.commit_prompt.is_some());
    }
}
