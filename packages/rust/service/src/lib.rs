//! What a Rust service of a knowledge base does beside the Archivist.
//!
//! A service that keeps a projection of the record follows it by one rule
//! (`follower`), and does each resource's work in a lane of its own
//! (`lanes`). Before it touches anything it keeps, it asks the knowledge base
//! which it is (`knowledge_base`), and connects to what it cannot start
//! without (`connect`). It reads the catalog over the bus (`catalog`), asking
//! again while the Archivist does not answer yet. A resource's bytes
//! (`content`), its annotations and the record by position it reads from the
//! Archivist's own surface (`archivist`). It answers for its health on an
//! endpoint of its own (`health`), and stops when it is told to (`stopping`).
//! Each stream it opens at the gateway it opens as its agent (`stream`).

#![forbid(unsafe_code)]

pub mod archivist;
pub mod catalog;
pub mod connect;
pub mod content;
pub mod follower;
mod guarded;
pub mod health;
pub mod knowledge_base;
pub mod lanes;
#[cfg(test)]
mod python_census;
pub mod stopping;
pub mod stream;
#[cfg(feature = "testing")]
pub mod testing;
mod until_answered;
