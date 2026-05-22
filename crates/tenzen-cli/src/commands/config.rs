//! `tz config` — modify the subset of Tenzen configuration wired to the CLI.

use clap::{Subcommand, ValueEnum};
use miette::{IntoDiagnostic, Result};
use tenzen_core::{Identity, RepoConfig, SigningBackend};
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

/// CLI-facing alias for [`tenzen_core::SigningBackend`]. We can't derive
/// `ValueEnum` directly on the foreign type, so this lightweight shadow
/// gives `clap` the parsing it needs.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum BackendArg {
    /// SSH/Ed25519 (default).
    Ssh,
    /// GPG via the system `gpg` binary.
    Gpg,
    /// Sigstore via `gitsign` or `cosign`.
    Sigstore,
}

impl From<BackendArg> for SigningBackend {
    fn from(value: BackendArg) -> Self {
        match value {
            BackendArg::Ssh => Self::Ssh,
            BackendArg::Gpg => Self::Gpg,
            BackendArg::Sigstore => Self::Sigstore,
        }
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
        /// Which signing backend to use when enabling.
        #[arg(long, value_enum)]
        backend: Option<BackendArg>,
    },
}

/// Entry point for `tz config`.
#[allow(clippy::needless_pass_by_value)]
pub fn run(action: Action) -> Result<()> {
    match action {
        Action::Signing { value, backend } => signing(value, backend),
    }
}

fn signing(value: Toggle, backend: Option<BackendArg>) -> Result<()> {
    let cwd = std::env::current_dir().into_diagnostic()?;
    let repo = open_writable(&cwd)?;

    let mut oplog = Oplog::open(&repo).map_err(report)?;
    let before = repo.snapshot_state().map_err(report)?;

    let mut cfg = RepoConfig::load(repo.root()).map_err(report)?;
    let was = cfg.signing.enabled;
    let was_backend = cfg.signing.backend;
    cfg.signing.enabled = value.as_bool();
    if let Some(b) = backend {
        cfg.signing.backend = b.into();
    }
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
            backend: String,
            changed: bool,
        }
        crate::output::emit_data(
            "tz config",
            &SigningPayload {
                signing: cfg.signing.enabled,
                backend: cfg.signing.backend.as_str().to_string(),
                changed: was != cfg.signing.enabled || was_backend != cfg.signing.backend,
            },
        );
        return Ok(());
    }
    if was == cfg.signing.enabled && was_backend == cfg.signing.backend {
        println!(
            "Signing is already {} ({} backend) — no change.",
            if cfg.signing.enabled { "on" } else { "off" },
            cfg.signing.backend.as_str(),
        );
    } else if cfg.signing.enabled {
        println!(
            "Signing enabled with the {} backend.",
            cfg.signing.backend.as_str()
        );
        match cfg.signing.backend {
            SigningBackend::Ssh => {
                println!("  Uses ~/.ssh/id_ed25519 by default (override via [signing] key_path).");
            }
            SigningBackend::Gpg => {
                println!("  Requires `gpg` on PATH. Override the key via [signing] key_id.");
            }
            SigningBackend::Sigstore => {
                println!(
                    "  Requires `gitsign` or `cosign` on PATH. See https://docs.sigstore.dev/."
                );
            }
        }
    } else {
        println!("Signing disabled. New commits will not be signed.");
    }
    Ok(())
}
