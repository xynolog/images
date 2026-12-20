//! What a Xynolog service asks of a model, with no provider in it: the
//! client every driver is, what it answers and how it fails (`client`,
//! `error`); reading a reply as the array asked for, and what it cost
//! (`structured`, `tokens`); the schema a provider holds that array to
//! (`schema`); a prompt's tokens against a model's window,
//! before a provider has counted anything (`estimate`); what is known of a
//! model whose provider does not say it (`catalogue`); what a driver learns
//! once for every caller (`once`); the answer a service gives the bus's
//! requests for its models' limits (`limits_report`); the counts of each
//! generation (`telemetry`); and the lines logged of them (`said`).
//!
//! No network crate and no vendor's is linked here. The drivers are
//! `xynolog-inference-drivers`, which only a service's binary links, and a
//! service's logic names only what is here.
//! `packages/rust/scripts/check-dependency-boundaries.sh` holds it.

#![forbid(unsafe_code)]

pub mod catalogue;
pub mod client;
pub mod error;
pub mod estimate;
pub mod limits_report;
pub mod once;
pub mod said;
pub mod schema;
pub mod structured;
pub mod telemetry;
pub mod tokens;
