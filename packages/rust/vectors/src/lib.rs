//! The vector index and the embedding provider, as the services that index
//! and search ask them. The index is a `VectorStore` to the service that
//! writes it and a `VectorReader` to one that searches it, and a provider is
//! an `EmbeddingProvider`. What a point of the index holds is `payload`'s to
//! say, so that a point one store wrote is read the same by another.
//!
//! No network crate and no vendor's is linked here: each implementation is
//! in `xynolog-vectors-drivers`, and a service's logic names only these
//! traits. `packages/rust/scripts/check-dependency-boundaries.sh` holds it.

#![forbid(unsafe_code)]

pub mod embedding;
pub mod merge;
pub mod payload;
#[cfg(test)]
mod python_census;
pub mod store;
