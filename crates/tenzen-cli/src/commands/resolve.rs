//! `tz resolve` — resolve a conflicted path.

use std::path::PathBuf;

use clap::{Args as ClapArgs, ValueEnum};
use miette::Result;

/// Resolver tool selection.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Tool {
    /// Use the built-in three-way TUI resolver.
    Tui,
    /// Spawn the user's `$EDITOR` on the conflicted file.
    Editor,
}

/// Arguments accepted by `tz resolve`.
#[derive(ClapArgs, Debug)]
pub struct Args {
    /// Path of the file to resolve.
    pub path: PathBuf,
    /// Tool to use for resolution.
    #[arg(long, value_enum, default_value_t = Tool::Tui)]
    pub tool: Tool,
}

/// Entry point for `tz resolve`.
pub fn run(_args: Args) -> Result<()> {
    crate::error::not_implemented("tz resolve")
}
