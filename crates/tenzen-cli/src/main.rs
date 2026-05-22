//! `tz` — the Tenzen command-line interface.
//!
//! Parses arguments, installs miette's pretty panic/report handlers,
//! and dispatches to the per-subcommand handlers in [`commands`].

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use std::process::ExitCode;

use clap::Parser;
use miette::Diagnostic;

mod cli;
mod commands;
mod error;
mod output;
mod suggest;

fn main() -> ExitCode {
    miette::set_panic_hook();
    let cli = cli::Cli::parse();
    output::init(cli.output);
    let command_label = cli.command.label();
    match cli.run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(report) => {
            if output::is_json() {
                render_json_error(command_label, &report);
            } else {
                eprintln!("{report:?}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Pulls the diagnostic code / help text out of a [`miette::Report`] and
/// hands the result to [`output::emit_error`].
///
/// Suggestion text is folded into the structured envelope by reading
/// the error variants that carry a `suggestion` field (see
/// [`error::extract_suggestion`]).
fn render_json_error(command: &'static str, report: &miette::Report) {
    let diag: &dyn Diagnostic = report.as_ref();
    let code = diag
        .code()
        .map_or_else(|| "tenzen::cli::unknown".to_string(), |c| c.to_string());
    let message = report.to_string();
    let help = diag.help().map(|h| h.to_string());
    let suggestion = error::extract_suggestion(report);
    output::emit_error(
        command,
        &code,
        &message,
        help.as_deref(),
        suggestion.as_deref(),
    );
}
