//! The implementations of `xynolog-vectors`' traits, and the factory that
//! makes the one a service's configuration names.
//!
//! | Module | Feature | What it is |
//! |---|---|---|
//! | `memory` | none | The index in the process's memory: for tests, and for no deployment |
//! | `mock` | none | An embedding provider that asks nobody: for tests |
//! | `qdrant` | `qdrant` | The index in a Qdrant, over its HTTP API: a store, and a reader, which makes nothing |
//! | `ollama` | `ollama` | The embedding provider Ollama, over its HTTP API |
//! | `voyage` | `voyage` | The embedding provider Voyage, over its HTTP API |
//! | `factory` | none | The store, the reader and the provider a service's configuration names. A reader has no write |
//!
//! A service's binary is its only crate that depends on this one: its logic
//! names `xynolog-vectors`' traits alone.

#![forbid(unsafe_code)]

pub mod factory;
pub mod memory;
pub mod mock;
#[cfg(feature = "ollama")]
pub mod ollama;
#[cfg(all(test, feature = "qdrant", feature = "ollama", feature = "voyage"))]
mod python_census;
#[cfg(feature = "qdrant")]
pub mod qdrant;
#[cfg(any(feature = "ollama", feature = "voyage"))]
mod requests;
#[cfg(feature = "voyage")]
pub mod voyage;
