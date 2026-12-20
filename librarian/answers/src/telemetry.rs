//! What a Librarian tells OpenTelemetry of its own work: the gathers and the
//! reference searches that went without something.
//!
//! The meter is taken from `opentelemetry::global` under the SDK's scope at
//! each count, so a provider the process installs later is counted to all
//! the same; with none installed nothing is recorded.

use opentelemetry::{KeyValue, global};

use crate::reads::{Degraded, Projection, SearchSource, SearchesDegraded};

/// Add one to the count named `name`, with `key` as `value`.
fn count(name: &'static str, key: &'static str, value: &'static str) {
    global::meter(xynolog::telemetry::SCOPE)
        .u64_counter(name)
        .build()
        .add(1, &[KeyValue::new(key, value)]);
}

/// The count of the gathers that went without something.
pub struct GatherDegraded;

impl Degraded for GatherDegraded {
    fn note(&self, projection: Projection) {
        count("xynolog.gather.degraded", "projection", projection.as_str());
    }
}

/// The count of the reference searches that went without something.
pub struct SearchDegraded;

impl SearchesDegraded for SearchDegraded {
    fn note(&self, source: SearchSource) {
        count("xynolog.search.degraded", "source", source.as_str());
    }
}
