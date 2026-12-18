//! What the Weaver does as it follows the record (protocol/contract/WEAVER.md):
//! which events its fold applies, and what each asks of the graph.
//!
//! It names the graph by `xynolog-graph`'s types alone, and reaches no store:
//! the binary hands the one its configuration names to whoever writes what
//! the fold answers.

#![forbid(unsafe_code)]

pub mod fold;
pub mod folded;
