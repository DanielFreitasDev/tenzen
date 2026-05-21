//! `tz undo` — undo the last operation recorded in the oplog.

use miette::Result;

/// Entry point for `tz undo`.
pub fn run() -> Result<()> {
    crate::error::not_implemented("tz undo")
}
