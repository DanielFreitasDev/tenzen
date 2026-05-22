//! `tz ui` — open the Tenzen terminal UI.

use miette::{IntoDiagnostic, Result};

use crate::commands::open_writable;
use crate::error::InteractiveOnly;

/// Entry point for `tz ui`.
pub fn run() -> Result<()> {
    if crate::output::is_json() {
        return Err(InteractiveOnly { command: "tz ui" }.into());
    }
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    tenzen_tui::run_launcher(&repo)
}
