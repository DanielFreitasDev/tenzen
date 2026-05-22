//! Output-format plumbing for the `--output text|json` global flag.
//!
//! The global `--output` flag is parsed in `cli.rs` and stored here in a
//! process-wide [`OnceLock`]; every command branches on [`is_json`] to
//! pick between its existing text rendering and the JSON envelope built
//! by [`emit_data`] / [`emit_error`].
//!
//! ## JSON envelope shape
//!
//! Success (stdout):
//!
//! ```json
//! {"command": "tz status", "ok": true, "data": { ... }}
//! ```
//!
//! Error (stderr, non-zero exit):
//!
//! ```json
//! {"command": "tz commit", "ok": false,
//!  "error": {"code": "tenzen::cli::missing_identity",
//!            "message": "...", "help": "...", "suggestion": null}}
//! ```
//!
//! All envelopes are pretty-printed.

use std::sync::OnceLock;

use clap::ValueEnum;
use serde::Serialize;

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
pub fn current() -> OutputFormat {
    FORMAT.get().copied().unwrap_or(OutputFormat::Text)
}

/// `true` when the user passed `--output json`.
pub fn is_json() -> bool {
    matches!(current(), OutputFormat::Json)
}

#[derive(Serialize)]
struct SuccessEnvelope<'a, T: Serialize> {
    command: &'a str,
    ok: bool,
    data: &'a T,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    command: &'a str,
    ok: bool,
    error: ErrorBody<'a>,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: &'a str,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    help: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    suggestion: Option<&'a str>,
}

/// Emits a success JSON envelope to stdout.
///
/// Intended for commands that have just computed a serialisable report.
/// Pretty-printed with a trailing newline so the output is shell-friendly.
pub fn emit_data<T: Serialize>(command: &str, data: &T) {
    let envelope = SuccessEnvelope {
        command,
        ok: true,
        data,
    };
    match serde_json::to_string_pretty(&envelope) {
        Ok(s) => println!("{s}"),
        Err(e) => eprintln!("internal error: failed to serialize JSON output: {e}"),
    }
}

/// Emits an error JSON envelope to stderr.
///
/// `code` is the `miette` diagnostic code (`"tenzen::cli::*"`). `help`
/// and `suggestion` are optional; missing fields are omitted from the
/// JSON object.
pub fn emit_error(
    command: &str,
    code: &str,
    message: &str,
    help: Option<&str>,
    suggestion: Option<&str>,
) {
    let envelope = ErrorEnvelope {
        command,
        ok: false,
        error: ErrorBody {
            code,
            message,
            help,
            suggestion,
        },
    };
    match serde_json::to_string_pretty(&envelope) {
        Ok(s) => eprintln!("{s}"),
        Err(e) => eprintln!("internal error: failed to serialize JSON error: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_envelope_round_trip() {
        let envelope = SuccessEnvelope {
            command: "tz status",
            ok: true,
            data: &serde_json::json!({"branch": "main"}),
        };
        let s = serde_json::to_string(&envelope).unwrap();
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["command"], "tz status");
        assert_eq!(v["ok"], true);
        assert_eq!(v["data"]["branch"], "main");
    }

    #[test]
    fn error_envelope_skips_missing_fields() {
        let envelope = ErrorEnvelope {
            command: "tz commit",
            ok: false,
            error: ErrorBody {
                code: "tenzen::cli::missing_identity",
                message: "no identity",
                help: None,
                suggestion: None,
            },
        };
        let s = serde_json::to_string(&envelope).unwrap();
        assert!(!s.contains("help"));
        assert!(!s.contains("suggestion"));
        assert!(s.contains("missing_identity"));
    }
}
