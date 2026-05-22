//! The shared `App` pattern — every screen implements [`App`] and is
//! driven by [`run_app`].

use std::io;

use crossterm::event::{self, Event};
use miette::{IntoDiagnostic, Result};
use ratatui::backend::CrosstermBackend;
use ratatui::Frame;
use ratatui::Terminal;

use crate::terminal::{self, TerminalGuard};

/// What a [`run_app`] iteration decided to do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Keep looping (the default after every non-quit key).
    Continue,
    /// Leave the input loop and return to the caller.
    Quit,
    /// Used only by the launcher: leave the loop and let the caller
    /// dispatch into the named sub-screen.
    Launch(Screen),
}

/// Which sub-screen a [`Outcome::Launch`] picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Screen {
    /// Interactive status.
    Status,
    /// Diff viewer (working-tree changes).
    Diff,
    /// History viewer.
    History,
    /// Operation log.
    Oplog,
    /// Conflict resolver (on the first conflict, or no-op).
    Conflicts,
}

/// One TUI screen — a state machine that draws itself and reacts to key
/// events.
pub(crate) trait App {
    /// Render one frame.
    fn draw(&mut self, frame: &mut Frame<'_>);

    /// Handle one input event. Most screens only care about
    /// [`Event::Key`]; the default [`Outcome::Continue`] return is fine
    /// for everything else.
    fn handle_event(&mut self, event: Event) -> Outcome;
}

/// Runs `app` against the real terminal until it returns
/// [`Outcome::Quit`] or [`Outcome::Launch`].
pub(crate) fn run_app<A: App>(app: &mut A) -> Result<Outcome> {
    terminal::install().into_diagnostic()?;
    let _guard = TerminalGuard;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend).into_diagnostic()?;
    loop {
        terminal.draw(|f| app.draw(f)).into_diagnostic()?;
        let event = event::read().into_diagnostic()?;
        match app.handle_event(event) {
            Outcome::Continue => {}
            Outcome::Quit => return Ok(Outcome::Quit),
            Outcome::Launch(s) => return Ok(Outcome::Launch(s)),
        }
    }
}
