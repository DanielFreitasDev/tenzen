//! `tenzen-oplog` — operation log and universal undo/redo.
//!
//! The oplog is the immutable, append-only journal of every mutation
//! the user runs against a Tenzen repository. It powers `tz undo`,
//! `tz redo`, `tz oplog`, and `tz restore`. See the crate-level types
//! [`Oplog`], [`OpEntry`], [`OpKind`], and [`OpId`] for the moving
//! parts.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod op;
mod store;

pub use op::{
    BranchUpdate, IdentitySnapshot, OpEntry, OpId, OpKind, RebaseRewrite, RefUpdate,
};
pub use store::{Oplog, RedoReport, RestoreReport, UndoReport};
pub use tenzen_core::TenzenError as Error;

/// Returns the `tenzen-oplog` crate's semantic version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_non_empty() {
        assert!(!super::version().is_empty());
    }
}
