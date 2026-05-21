//! Per-subcommand handlers for the `tz` CLI.
//!
//! Each module owns:
//! * a `clap`-derive `Args` (and/or `Action` enum) describing its argv shape, and
//! * a `run(...)` function returning [`miette::Result`].
//!
//! In Phase 0, every `run` delegates to [`crate::error::not_implemented`].

pub mod branch;
pub mod clone;
pub mod commit;
pub mod config;
pub mod conflicts;
pub mod dependency;
pub mod diff;
pub mod file;
pub mod history;
pub mod init;
pub mod large;
pub mod merge;
pub mod oplog;
pub mod redo;
pub mod resolve;
pub mod restore;
pub mod stage;
pub mod status;
pub mod sync;
pub mod ui;
pub mod undo;
pub mod unstage;
