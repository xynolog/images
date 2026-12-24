//! The Xynolog gateway: it authenticates, validates frames against the spec,
//! stamps who sent them, relays them over the signal plane, keeps the reply
//! records, replays missed events from the Archivist, and pipes bytes to and
//! from it. Everything it serves is what protocol/specs/ declares.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic
    )
)]

pub mod app;
pub mod archivist;
pub mod composition;
pub mod config;
pub mod emit_keys;
pub mod http;
pub mod ledger;
pub mod limits;
pub mod metrics;
pub mod principal;
pub mod rates;
pub mod refusals;
pub mod routes;
pub mod signal;
pub mod stream_counts;
#[cfg(test)]
mod testing;
pub mod tokens;
