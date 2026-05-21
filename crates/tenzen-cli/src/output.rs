//! Output-format plumbing for the `--output text|json` global flag.
//!
//! Phase 0 stores the selected format in a process-wide `OnceLock` so
//! later commands can read it back. The full text/JSON renderer arrives
//! in Phase 9.

use std::sync::OnceLock;

use clap::ValueEnum;

/// Output format for machine-consumable command output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    /// Human-readable text (default).
    Text,
    /// Structured JSON, one object per command.
    Json,
}

static FORMAT: OnceLock<OutputFormat> = OnceLock::new();

/// Records the user's chosen output format for the lifetime of the process.
///
/// Only the first call wins; subsequent calls are ignored.
pub fn init(fmt: OutputFormat) {
    let _ = FORMAT.set(fmt);
}

/// Returns the currently-selected output format, falling back to [`OutputFormat::Text`].
#[allow(dead_code)] // consumed once Phase 1 commands produce real output.
pub fn current() -> OutputFormat {
    FORMAT.get().copied().unwrap_or(OutputFormat::Text)
}
