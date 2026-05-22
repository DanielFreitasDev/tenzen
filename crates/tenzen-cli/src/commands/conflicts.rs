//! `tz conflicts` — list pending conflicts.

use miette::{IntoDiagnostic, Result};

use crate::commands::open_writable;
use crate::error::report;

/// Entry point for `tz conflicts`.
pub fn run() -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let conflicts = repo.list_conflicts().map_err(report)?;
    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct ConflictsPayload {
            paths: Vec<String>,
        }
        crate::output::emit_data(
            "tz conflicts",
            &ConflictsPayload {
                paths: conflicts.iter().map(|c| c.path.clone()).collect(),
            },
        );
        return Ok(());
    }
    if conflicts.is_empty() {
        println!("no conflicts");
        return Ok(());
    }
    for c in &conflicts {
        println!("{}", c.path);
    }
    Ok(())
}
