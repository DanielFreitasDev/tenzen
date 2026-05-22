//! Clap-derive command tree for the `tz` binary.
//!
//! Every roadmap verb from `tenzen.md` is wired here. In Phase 0, each
//! leaf handler bails with [`crate::error::NotImplemented`]; later phases
//! replace the stubs with real implementations one by one.

use clap::{Parser, Subcommand};
use miette::Result;

pub use crate::output::OutputFormat;

#[derive(Parser, Debug)]
#[command(
    name = "tz",
    bin_name = "tz",
    version,
    propagate_version = true,
    arg_required_else_help = true,
    about = "Tenzen — the Git-compatible VCS",
    long_about = "Tenzen — a Git-compatible VCS that fixes Git's worst ergonomic problems."
)]
pub struct Cli {
    /// Output format for machine consumption.
    #[arg(long, value_enum, global = true, default_value_t = OutputFormat::Text)]
    pub output: OutputFormat,

    /// Increase verbosity (-v, -vv).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    #[command(subcommand)]
    pub command: Command,
}

/// Top-level subcommands.
#[derive(Subcommand, Debug)]
pub enum Command {
    /// Create a new Tenzen repository in the current directory.
    Init(crate::commands::init::Args),
    /// Clone a remote repository.
    Clone(crate::commands::clone::Args),

    /// Show working-tree and stage status.
    Status(crate::commands::status::Args),
    /// Add paths to the stage.
    Stage(crate::commands::stage::Args),
    /// Remove paths from the stage.
    Unstage(crate::commands::unstage::Args),

    /// Create a commit (or undo the last one with `tz commit undo`).
    Commit(crate::commands::commit::Args),

    /// Branch management.
    Branch {
        #[command(subcommand)]
        action: crate::commands::branch::Action,
    },

    /// File-scoped operations.
    File {
        #[command(subcommand)]
        action: crate::commands::file::Action,
    },

    /// Show commit history (or rewrite it with `tz history rewrite`).
    History(crate::commands::history::Args),

    /// Synchronise with the remote (fetch + rebase/merge + push).
    Sync(crate::commands::sync::Args),

    /// Show changes between commits, trees, or the working tree.
    Diff(crate::commands::diff::Args),

    /// Merge a branch into the current branch.
    Merge(crate::commands::merge::Args),

    /// Undo the last operation recorded in the oplog.
    Undo,
    /// Redo the last undone operation.
    Redo,
    /// Show the operation log.
    Oplog(crate::commands::oplog::Args),
    /// Restore the repository state to an oplog entry.
    Restore(crate::commands::restore::Args),

    /// List pending conflicts.
    Conflicts,
    /// Resolve a conflicted path.
    Resolve(crate::commands::resolve::Args),

    /// Manage large-file tracking.
    Large {
        #[command(subcommand)]
        action: crate::commands::large::Action,
    },

    /// Manage sparse-checkout patterns.
    Sparse {
        #[command(subcommand)]
        action: crate::commands::sparse::Action,
    },

    /// Run repository maintenance (prune unreachable objects).
    Maintenance(crate::commands::maintenance::Args),

    /// Read or modify Tenzen configuration.
    Config {
        #[command(subcommand)]
        action: crate::commands::config::Action,
    },

    /// Manage versioned dependencies (replaces submodules).
    Dependency {
        #[command(subcommand)]
        action: crate::commands::dependency::Action,
    },

    /// Open the Tenzen terminal UI.
    Ui,
}

impl Cli {
    /// Dispatches the parsed command to its handler.
    pub fn run(self) -> Result<()> {
        // Touch every internal library so the link graph is real (and so
        // anyone reading `tz --version --verbose` sees them). The values
        // are unused in Phase 0; the references prevent "unused crate"
        // warnings under workspace-wide pedantic clippy.
        let _crates = [
            tenzen_core::version(),
            tenzen_storage::version(),
            tenzen_oplog::version(),
            tenzen_diff::version(),
            tenzen_net::version(),
            tenzen_tui::version(),
        ];

        match self.command {
            Command::Init(a) => crate::commands::init::run(a),
            Command::Clone(a) => crate::commands::clone::run(a),
            Command::Status(a) => crate::commands::status::run(a),
            Command::Stage(a) => crate::commands::stage::run(a),
            Command::Unstage(a) => crate::commands::unstage::run(a),
            Command::Commit(a) => crate::commands::commit::run(a),
            Command::Branch { action } => crate::commands::branch::run(action),
            Command::File { action } => crate::commands::file::run(action),
            Command::History(a) => crate::commands::history::run(a),
            Command::Sync(a) => crate::commands::sync::run(a),
            Command::Diff(a) => crate::commands::diff::run(a),
            Command::Merge(a) => crate::commands::merge::run(a),
            Command::Undo => crate::commands::undo::run(),
            Command::Redo => crate::commands::redo::run(),
            Command::Oplog(a) => crate::commands::oplog::run(a),
            Command::Restore(a) => crate::commands::restore::run(a),
            Command::Conflicts => crate::commands::conflicts::run(),
            Command::Resolve(a) => crate::commands::resolve::run(a),
            Command::Large { action } => crate::commands::large::run(action),
            Command::Sparse { action } => crate::commands::sparse::run(action),
            Command::Maintenance(a) => crate::commands::maintenance::run(a),
            Command::Config { action } => crate::commands::config::run(action),
            Command::Dependency { action } => crate::commands::dependency::run(action),
            Command::Ui => crate::commands::ui::run(),
        }
    }
}
