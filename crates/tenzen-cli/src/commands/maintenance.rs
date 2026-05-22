//! `tz maintenance` — prune unreachable loose and large objects.

use clap::Args as ClapArgs;
use miette::{IntoDiagnostic, Result};
use tenzen_core::Identity;
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Arguments accepted under `tz maintenance`.
///
/// Phase 6 only has one subaction (`run`), which is the default and only
/// behaviour today. The struct exists so future flags (`--dry-run`,
/// `--prune-only`) have a place to land.
#[derive(ClapArgs, Debug)]
pub struct Args {}

/// Entry point for `tz maintenance`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(_args: Args) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;
    let result = repo.maintenance_prune().map_err(report)?;
    let after = repo.snapshot_state().map_err(report)?;
    let identity = Identity::resolve_optional(repo.root()).map_err(report)?;

    let description = format!(
        "maintenance: pruned {} loose, {} large ({} bytes)",
        result.loose_pruned, result.large_pruned, result.large_bytes_pruned
    );
    oplog
        .record(
            OpKind::MaintenanceRun {
                loose_pruned: result.loose_pruned,
                large_pruned: result.large_pruned,
                large_bytes_pruned: result.large_bytes_pruned,
            },
            description,
            identity.as_ref(),
            before,
            after,
        )
        .map_err(report)?;

    if crate::output::is_json() {
        crate::output::emit_data("tz maintenance", &result);
    } else {
        println!("Maintenance complete.");
        println!("  loose objects pruned: {}", result.loose_pruned);
        println!("  large objects pruned: {}", result.large_pruned);
        println!("  large bytes reclaimed: {}", result.large_bytes_pruned);
    }
    Ok(())
}
