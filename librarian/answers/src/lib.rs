//! What the Librarian answers (protocol/contract/LIBRARIAN.md), worked out
//! from what it is handed to read: the graph, the vector index, the record,
//! a resource's bytes and a model.
//!
//! Each is behind a trait, and nothing here names what is behind one: the
//! binary hands over the drivers its configuration names. Nothing here
//! writes a store either.
//!
//! An offset into a text, a window and every cut count Unicode code points.

#![forbid(unsafe_code)]

pub mod annotation_gather;
pub mod asked;
mod bounds;
mod cut;
pub mod gathering;
pub mod grace;
pub mod knowledge_graph;
pub mod librarian;
pub mod limit;
pub mod naming;
pub mod places;
pub mod progress;
pub mod prompts;
#[cfg(test)]
mod python_census;
pub mod reads;
pub mod record;
pub mod reference_search;
pub mod referenced_by;
pub mod replies;
pub mod resource_gather;
pub mod resource_text;
mod said;
pub mod score;
pub mod searching;
pub mod summary;
pub mod telemetry;
pub mod text_search;
pub mod window;
