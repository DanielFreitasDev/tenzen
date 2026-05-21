//! `tz` — the Tenzen command-line interface.
//!
//! Parses arguments, installs miette's pretty panic/report handlers,
//! and dispatches to the per-subcommand handlers in [`commands`].

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use clap::Parser;
use miette::Result;

mod cli;
mod commands;
mod error;
mod output;

fn main() -> Result<()> {
    miette::set_panic_hook();
    let cli = cli::Cli::parse();
    output::init(cli.output);
    cli.run()
}
