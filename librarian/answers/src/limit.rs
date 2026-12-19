//! The limit of a search: the fewest answers a request may ask for. This is
//! the one place that says what the bound is, and in what words.

use std::fmt;

/// The fewest answers a search may be limited to.
pub const LEAST_LIMIT: u16 = 1;

/// A search's limit is less than `LEAST_LIMIT`: nothing is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitRefused;

impl fmt::Display for LimitRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "limit must be at least {LEAST_LIMIT}")
    }
}

impl std::error::Error for LimitRefused {}

/// Refuse a limit that is stated and is less than `LEAST_LIMIT`.
pub fn refuse_limit_below_least(limit: Option<u16>) -> Result<(), LimitRefused> {
    match limit {
        Some(stated) if stated < LEAST_LIMIT => Err(LimitRefused),
        _ => Ok(()),
    }
}
