//! One module per visual screen.

pub(crate) mod conflicts;
pub(crate) mod diff;
pub(crate) mod history;
pub(crate) mod launcher;
pub(crate) mod oplog;
pub(crate) mod status;

#[cfg(test)]
pub(crate) mod testing;
