//! `tz restore` — restore the repository state to an oplog entry.

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_oplog::{OpId, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Arguments accepted by `tz restore`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Identifier of the oplog entry to restore to (e.g. `op-7`).
    pub op_id: String,
}

/// Entry point for `tz restore`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;
    let op_id: OpId = args.op_id.parse().map_err(report)?;
    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let report_out = oplog.restore(&repo, &op_id).map_err(report)?;
    if crate::output::is_json() {
        crate::output::emit_data("tz restore", &report_out);
    } else {
        println!(
            "Restored to {}: {}",
            report_out.target, report_out.description
        );
    }
    Ok(())
}
