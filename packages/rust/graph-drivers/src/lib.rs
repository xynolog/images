//! The implementations of `xynolog-graph`'s traits, and the factory that
//! makes the store or the reader a service's configuration names.
//!
//! | Module | What it is |
//! |---|---|
//! | `memory` | The graph in the process's memory: for tests, and for no deployment |
//! | `neo4j` | The graph in a Neo4j, over Bolt or its Query API (feature `neo4j`) |
//! | `factory` | The store and the reader a `GraphConfig` names |
//!
//! A service's binary is its only crate that depends on this one: its logic
//! names `xynolog-graph`'s traits alone.

#![forbid(unsafe_code)]

pub mod factory;
pub mod memory;
#[cfg(feature = "neo4j")]
pub mod neo4j;
