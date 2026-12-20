//! What a Librarian tells OpenTelemetry of its own work: the gathers that
//! went without something.
//!
//! The meter is taken from `opentelemetry::global` under the SDK's scope at
//! each count, so a provider the process installs later is counted to all
//! the same; with none installed nothing is recorded.

use opentelemetry::{KeyValue, global};

use crate::reads::{Degraded, Projection};

const DEGRADED: &str = "xynolog.gather.degraded";

/// The count of the gathers that went without something.
pub struct GatherDegraded;

impl Degraded for GatherDegraded {
    fn note(&self, projection: Projection) {
        global::meter(xynolog::telemetry::SCOPE)
            .u64_counter(DEGRADED)
            .build()
            .add(1, &[KeyValue::new("projection", projection.as_str())]);
    }
}
