//! What a Xynolog service asks of a model, with no provider in it: the
//! client every driver is, what it answers and how it fails (`client`,
//! `error`); reading a reply as the array asked for, and what it cost
//! (`structured`, `tokens`); a prompt's tokens against a model's window,
//! before a provider has counted anything (`estimate`); what a driver learns
//! once for every caller (`once`); the answer a service gives the bus's
//! requests for its models' limits (`limits_report`); and the counts of each
//! generation (`telemetry`).
//!
//! No network crate and no vendor's is linked here. The drivers will be
//! `xynolog-inference-drivers` (P2 of `rust-inference.md`), which only a
//! service's binary links, and a service's logic names only what is here.
//! `packages/rust/scripts/check-dependency-boundaries.sh` holds it.

#![forbid(unsafe_code)]

pub mod client;
pub mod error;
pub mod estimate;
pub mod limits_report;
pub mod once;
pub mod structured;
pub mod telemetry;
pub mod tokens;
