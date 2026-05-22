//! `tz undo` — undo the last operation recorded in the oplog.

use miette::{IntoDiagnostic, Result};
use tenzen_oplog::Oplog;

use crate::commands::open_writable;
use crate::error::report;

/// Entry point for `tz undo`.
pub fn run() -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let report_out = oplog.undo(&repo).map_err(report)?;
    if crate::output::is_json() {
        crate::output::emit_data("tz undo", &report_out);
    } else {
        println!("Undid {}: {}", report_out.undone, report_out.description);
    }
    Ok(())
}
