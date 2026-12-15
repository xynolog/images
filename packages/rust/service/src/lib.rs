//! What a Rust service of a knowledge base does beside the Archivist.
//!
//! A service that keeps a projection of the record follows it by one rule
//! (`follower`), and does each resource's work in a lane of its own
//! (`lanes`).

#![forbid(unsafe_code)]

pub mod follower;
mod guarded;
pub mod lanes;
