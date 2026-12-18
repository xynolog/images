//! The graph, as the services that write and read it ask it. The graph is a
//! projection of a knowledge base's record, kept for the queries only a
//! graph answers. The service that writes it is handed a `GraphDatabase`,
//! and one that only reads it a `GraphReader`, which has the reads and
//! nothing that writes. What a node holds is `codec`'s to say and is the
//! same in every store; a store keeps its own dialect and decides nothing
//! about the shape.
//!
//! No network crate and no vendor's is linked here: each store is in
//! `xynolog-graph-drivers`, and a service's logic names only these traits.
//! `packages/rust/scripts/check-dependency-boundaries.sh` holds it.

#![forbid(unsafe_code)]

pub mod codec;
pub mod database;
pub mod listing;
pub mod schema;
pub mod store;
