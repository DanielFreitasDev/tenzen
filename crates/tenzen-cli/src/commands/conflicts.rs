//! `tz conflicts` — list pending conflicts.

use miette::{IntoDiagnostic, Result};

use crate::commands::open_writable;
use crate::error::report;

/// Entry point for `tz conflicts`.
pub fn run() -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let conflicts = repo.list_conflicts().map_err(report)?;
    if conflicts.is_empty() {
        println!("no conflicts");
        return Ok(());
    }
    for c in &conflicts {
        println!("{}", c.path);
    }
    Ok(())
}
