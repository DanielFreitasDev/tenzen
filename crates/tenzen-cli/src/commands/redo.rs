//! `tz redo` — redo the last undone operation.

use miette::{IntoDiagnostic, Result};
use tenzen_oplog::Oplog;

use crate::commands::open_writable;
use crate::error::report;

/// Entry point for `tz redo`.
pub fn run() -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let report_out = oplog.redo(&repo).map_err(report)?;
    if crate::output::is_json() {
        crate::output::emit_data("tz redo", &report_out);
    } else {
        println!("Redid {}: {}", report_out.redone, report_out.description);
    }
    Ok(())
}
