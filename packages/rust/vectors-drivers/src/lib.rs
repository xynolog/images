//! The implementations of `xynolog-vectors`' traits, and the factory that
//! makes the one a service's configuration names.
//!
//! | Module | Feature | What it is |
//! |---|---|---|
//! | `memory` | none | The index in the process's memory: for tests, and for no deployment |
//! | `mock` | none | An embedding provider that asks nobody: for tests |
//!
//! A service's binary is its only crate that depends on this one: its logic
//! names `xynolog-vectors`' traits alone.

#![forbid(unsafe_code)]

pub mod memory;
pub mod mock;
