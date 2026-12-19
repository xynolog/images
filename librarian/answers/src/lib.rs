//! What the Librarian answers (protocol/contract/LIBRARIAN.md), worked out
//! from what it is handed to read: the graph, the vector index, the record,
//! a resource's bytes and a model.
//!
//! Each is behind a trait, and nothing here names what is behind one: the
//! binary hands over the drivers its configuration names. Nothing here
//! writes a store either.

#![forbid(unsafe_code)]
