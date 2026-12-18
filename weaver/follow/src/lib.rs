//! What the Weaver does as it follows the record (protocol/contract/WEAVER.md):
//! which events its fold applies and what each asks of the graph, the
//! reconcile a start ends with, the rebuild it answers, and the words of
//! what it logs.
//!
//! It names the graph by `xynolog-graph`'s types and traits alone, and no
//! store: the binary hands it the one its configuration names.

#![forbid(unsafe_code)]

pub mod apply;
pub mod fold;
pub mod folded;
pub mod reconcile;
pub mod said;
pub mod weaver;
