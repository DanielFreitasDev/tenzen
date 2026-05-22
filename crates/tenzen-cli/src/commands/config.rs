//! `tz config` — read or modify Tenzen configuration.

use clap::{Subcommand, ValueEnum};
use miette::{IntoDiagnostic, Result};
use tenzen_core::{Identity, RepoConfig};
use tenzen_oplog::{OpKind, Oplog};

use crate::commands::open_writable;
use crate::error::report;

/// Toggle value for `tz config signing`.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Toggle {
    /// Enable the setting.
    On,
    /// Disable the setting.
    Off,
}

impl Toggle {
    fn as_bool(self) -> bool {
        matches!(self, Self::On)
    }
}

/// Subcommands accepted under `tz config`.
#[derive(Subcommand, Debug)]
pub enum Action {
    /// Enable or disable commit signing.
    Signing {
        /// Whether to enable or disable signing.
        #[arg(value_enum)]
        value: Toggle,
    },
}

/// Entry point for `tz config`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(action: Action) -> Result<()> {
    match action {
        Action::Signing { value } => signing(value),
    }
}

fn signing(value: Toggle) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;

    let mut cfg = RepoConfig::load(repo.root()).map_err(report)?;
    let was = cfg.signing.enabled;
    cfg.signing.enabled = value.as_bool();
    cfg.save(repo.root()).map_err(report)?;

    let after = repo.snapshot_state().map_err(report)?;
    let identity = Identity::resolve_optional(repo.root()).map_err(report)?;

    let description = if cfg.signing.enabled {
        "enabled commit signing".to_string()
    } else {
        "disabled commit signing".to_string()
    };
    oplog
        .record(
            OpKind::ConfigSigningToggled {
                enabled: cfg.signing.enabled,
            },
            description,
            identity.as_ref(),
            before,
            after,
        )
        .map_err(report)?;

    if crate::output::is_json() {
        #[derive(serde::Serialize)]
        struct SigningPayload {
            signing: bool,
            changed: bool,
        }
        crate::output::emit_data(
            "tz config",
            &SigningPayload {
                signing: cfg.signing.enabled,
                changed: was != cfg.signing.enabled,
            },
        );
        return Ok(());
    }
    if was == cfg.signing.enabled {
        println!(
            "Signing is already {} — no change.",
            if cfg.signing.enabled { "on" } else { "off" }
        );
    } else if cfg.signing.enabled {
        println!("Signing enabled. New commits will be signed with the configured SSH key.");
    } else {
        println!("Signing disabled. New commits will not be signed.");
    }
    Ok(())
}
