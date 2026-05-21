//! CLI-facing diagnostics.
//!
//! Phase 0 ships a single diagnostic, [`NotImplemented`], returned by
//! every subcommand stub. It carries a structured `code` plus a `help`
//! string so users see actionable, machine-grokkable output instead of
//! a flat panic.
//!
//! Phase 1 will add diagnostics that exercise miette's full feature set
//! (`#[source_code]`, `#[label]`, `#[source]` chained to a
//! [`tenzen_core::TenzenError`]).

use miette::Diagnostic;
use thiserror::Error;

/// Returned by every Phase 0 subcommand stub.
#[derive(Error, Debug, Diagnostic)]
#[error("command not yet implemented: {command}")]
#[diagnostic(
    code(tenzen::cli::not_implemented),
    help(
        "This subcommand is part of the Tenzen roadmap but is not implemented yet. \
         See `tenzen.md` for the phase that delivers `{command}`."
    )
)]
pub struct NotImplemented {
    /// The fully-qualified command path, e.g. `"tz commit undo"`.
    pub command: &'static str,
}

/// Convenience: build and return a [`NotImplemented`] error.
pub fn not_implemented(command: &'static str) -> miette::Result<()> {
    Err(NotImplemented { command }.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_implemented_message_contains_command() {
        let err = NotImplemented {
            command: "tz status",
        };
        assert!(err.to_string().contains("tz status"));
    }

    #[test]
    fn not_implemented_helper_returns_err() {
        let result = not_implemented("tz status");
        assert!(result.is_err());
    }
}
