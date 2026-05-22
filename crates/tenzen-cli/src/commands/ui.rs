//! `tz ui` — open the Tenzen terminal UI.

use miette::{IntoDiagnostic, Result};

use crate::commands::open_writable;

/// Entry point for `tz ui`.
pub fn run() -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    tenzen_tui::run_launcher(&repo)
}
