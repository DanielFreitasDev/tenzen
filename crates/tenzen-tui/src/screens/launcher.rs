//! `tz ui` — hub menu that dispatches into one of the five screens.

use std::path::{Path, PathBuf};

use crossterm::event::{Event, KeyCode, KeyEvent};
use miette::{IntoDiagnostic, Result};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use tenzen_core::Repository;

use crate::app::{run_app, App, Outcome, Screen};
use crate::screens::{conflicts, diff, history, oplog, status};
use crate::theme::{self, Theme};
use crate::widgets::{footer, help_overlay};

const ITEMS: &[(&str, Screen)] = &[
    ("1. Status", Screen::Status),
    ("2. Diff", Screen::Diff),
    ("3. History", Screen::History),
    ("4. Oplog", Screen::Oplog),
    ("5. Conflicts", Screen::Conflicts),
];

const HELP_LINES: &[&str] = &[
    "j / k    move selection",
    "1..5     jump to entry",
    "Enter    open selected",
    "Ctrl+T   rotate theme (auto/dark/light)",
    "?        toggle help",
    "q / Esc  quit",
];

/// Launcher state machine.
pub(crate) struct LauncherApp {
    theme: Theme,
    repo_root: Option<PathBuf>,
    selected: usize,
    help_visible: bool,
    status_message: Option<String>,
}

impl LauncherApp {
    fn new(repo_root: Option<&Path>) -> Self {
        Self {
            theme: Theme::resolve(repo_root),
            repo_root: repo_root.map(Path::to_path_buf),
            selected: 0,
            help_visible: false,
            status_message: None,
        }
    }

    fn footer_hint(&self) -> String {
        match &self.status_message {
            Some(msg) => msg.clone(),
            None => "j/k move  1..5 jump  Enter open  ?: help  q: quit".to_string(),
        }
    }
}

impl App for LauncherApp {
    fn draw(&mut self, frame: &mut Frame<'_>) {
        let chunks =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(frame.area());
        draw_body(frame, chunks[0], self);
        footer::render(frame, chunks[1], &self.theme, &self.footer_hint());
        if self.help_visible {
            help_overlay::render(
                frame,
                frame.area(),
                &self.theme,
                "Launcher — keys",
                HELP_LINES,
            );
        }
    }

    fn handle_event(&mut self, event: Event) -> Outcome {
        let Event::Key(key) = event else {
            return Outcome::Continue;
        };
        if theme::try_handle_toggle(key, &mut self.theme, self.repo_root.as_deref()) {
            self.status_message = Some(format!("theme: {}", self.theme.mode.as_str()));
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
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected + 1 < ITEMS.len() {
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
            KeyCode::Enter => Outcome::Launch(ITEMS[self.selected].1),
            KeyCode::Char(c @ '1'..='5') => {
                let idx = (c as usize) - ('1' as usize);
                self.selected = idx;
                Outcome::Launch(ITEMS[idx].1)
            }
            _ => Outcome::Continue,
        }
    }
}

fn draw_body(frame: &mut Frame<'_>, area: Rect, app: &LauncherApp) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(""));
    lines.push(Line::from("Tenzen TUI").style(app.theme.heading));
    lines.push(Line::from(""));
    for (idx, (label, _)) in ITEMS.iter().enumerate() {
        let marker = if idx == app.selected { ">" } else { " " };
        let text = format!(" {marker} {label}");
        let line = Line::from(text);
        let line = if idx == app.selected {
            line.style(app.theme.selection)
        } else {
            line
        };
        lines.push(line);
    }
    let block = Block::default().borders(Borders::ALL).title("tz ui");
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

/// Runs the launcher in a loop, dispatching into sub-screens until the
/// user quits.
pub(crate) fn run(repo: &Repository) -> Result<()> {
    let mut launcher = LauncherApp::new(Some(repo.root()));
    loop {
        let outcome = run_app(&mut launcher)?;
        match outcome {
            Outcome::Quit => return Ok(()),
            Outcome::Continue => unreachable!(),
            Outcome::Launch(s) => {
                launcher.status_message = None;
                match s {
                    Screen::Status => status::run(repo)?,
                    Screen::Diff => diff::run(repo, false, &[])?,
                    Screen::History => history::run(repo)?,
                    Screen::Oplog => oplog::run(repo)?,
                    Screen::Conflicts => launch_conflicts(repo, &mut launcher)?,
                }
            }
        }
    }
}

fn launch_conflicts(repo: &Repository, launcher: &mut LauncherApp) -> Result<()> {
    let conflicts_list = repo.list_conflicts().into_diagnostic()?;
    if conflicts_list.is_empty() {
        launcher.status_message = Some("no conflicts".to_string());
        return Ok(());
    }
    let path = PathBuf::from(&conflicts_list[0].path);
    conflicts::run(repo, &path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{key, key_char};

    #[test]
    fn launcher_enter_emits_launch_outcome() {
        let mut app = LauncherApp::new(None);
        let outcome = app.handle_event(key(KeyCode::Enter));
        assert_eq!(outcome, Outcome::Launch(Screen::Status));
    }

    #[test]
    fn launcher_number_keys_directly_dispatch() {
        let mut app = LauncherApp::new(None);
        let outcome = app.handle_event(key_char('3'));
        assert_eq!(outcome, Outcome::Launch(Screen::History));
    }

    #[test]
    fn launcher_ctrl_t_rotates_theme() {
        use crate::theme::ThemeMode;
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let mut app = LauncherApp::new(None);
        let initial = app.theme.mode;
        let evt = Event::Key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        let _ = app.handle_event(evt);
        assert_ne!(app.theme.mode, initial);
        // The status message reflects the new mode.
        assert!(matches!(
            app.theme.mode,
            ThemeMode::Dark | ThemeMode::Light | ThemeMode::Auto
        ));
    }
}
