//! What a driver tells OpenTelemetry of each generation: the
//! `xynolog.inference.*` rows of Protocol's
//! `specs/src/service-telemetry/telemetry.json`.
//!
//! The meter is taken from `opentelemetry::global` under the SDK's scope at
//! each count, so a provider the process installs after a driver is made is
//! counted to all the same; with none installed nothing is recorded.

use xynolog::types::InferenceProvider;

use crate::tokens::Counts;

/// How a generation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Error,
}

/// One generation, counted once when it ends: as `ended` says, or, dropped
/// before that, as an error that cost nothing anyone counted. A generation
/// its caller cancelled is an error too.
pub struct Generation {
    begun: (),
}

impl Generation {
    /// A generation of `model`, of `provider`, from now.
    pub fn begun(provider: InferenceProvider, model: &str) -> Generation {
        let _ = (provider, model);
        todo!()
    }

    /// Count the generation as having ended so, with the tokens its provider
    /// reported. A count the provider did not report, and a count of none,
    /// adds nothing.
    pub fn ended(self, outcome: Outcome, counts: Counts) {
        let _ = (self.begun, outcome, counts);
        todo!()
    }
}
