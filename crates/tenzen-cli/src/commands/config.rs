//! `tz config` — read or modify Tenzen configuration.

use clap::{Subcommand, ValueEnum};
use miette::Result;

/// Toggle value for `tz config signing`.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Toggle {
    /// Enable the setting.
    On,
    /// Disable the setting.
    Off,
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
// Phase 0 stub: real implementation in Phase 7 will consume `action`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(action: Action) -> Result<()> {
    let command = match action {
        Action::Signing { .. } => "tz config signing",
    };
    crate::error::not_implemented(command)
}
