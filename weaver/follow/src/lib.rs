//! What the Weaver does as it follows the record (protocol/contract/WEAVER.md):
//! which events its fold applies, and what each asks of the graph.
//!
//! It names the graph by `xynolog-graph`'s types and traits alone, and no
//! store: the binary hands it the one its configuration names.

#![forbid(unsafe_code)]

pub mod apply;
pub mod fold;
pub mod folded;
