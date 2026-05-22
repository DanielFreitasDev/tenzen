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
    let mutating = matches!(
        cli.command,
        cli::Command::Stage(_)
            | cli::Command::Unstage(_)
            | cli::Command::Commit(_)
            | cli::Command::Branch { .. }
            | cli::Command::Merge(_)
            | cli::Command::Sync(_)
            | cli::Command::Push(_)
            | cli::Command::Undo
            | cli::Command::Redo
            | cli::Command::Restore(_)
            | cli::Command::Resolve(_)
            | cli::Command::Large { .. }
            | cli::Command::Sparse { .. }
            | cli::Command::Maintenance(_)
            | cli::Command::Dependency { .. }
            | cli::Command::History(_)
    );
    let result = cli.run();
    let exit = match &result {
        Ok(()) => ExitCode::SUCCESS,
        Err(report) => {
            if output::is_json() {
                render_json_error(command_label, report);
            } else {
                eprintln!("{report:?}");
            }
            ExitCode::FAILURE
        }
    };
    if result.is_ok() && mutating {
        // Best-effort: opportunistic gc only fires when the dispatched
        // mutation succeeded. Errors are swallowed inside
        // `maybe_auto_run` — they should never surface to the user
        // because this is a background concern.
        if let Ok(cwd) = std::env::current_dir() {
            if let Ok(tenzen_core::DiscoverResult::Tenzen(repo)) =
                tenzen_core::Repository::discover(&cwd)
            {
                tenzen_core::maybe_auto_run(&repo);
            }
        }
    }
    exit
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
