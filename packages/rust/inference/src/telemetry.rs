//! What a driver tells OpenTelemetry of each generation: the
//! `xynolog.inference.*` rows of Protocol's
//! `specs/src/service-telemetry/telemetry.json`.
//!
//! The meter is taken from `opentelemetry::global` under the SDK's scope at
//! each count, so a provider the process installs after a driver is made is
//! counted to all the same; with none installed nothing is recorded.

use opentelemetry::{KeyValue, global};
use tokio::time::Instant;
use xynolog::types::InferenceProvider;

use crate::tokens::Counts;

const CALLS: &str = "xynolog.inference.calls";
const DURATION: &str = "xynolog.inference.duration";
const TOKENS: &str = "xynolog.inference.tokens";

/// How a generation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Error,
}

impl Outcome {
    /// How a generation ended, by what was `read` of its answer.
    pub fn of<T, E>(read: &Result<T, E>) -> Outcome {
        match read {
            Ok(_) => Outcome::Success,
            Err(_) => Outcome::Error,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Outcome::Success => "success",
            Outcome::Error => "error",
        }
    }
}

/// One generation, counted once when it ends: as `ended` says, or, dropped
/// before that, as an error that cost nothing anyone counted. A generation
/// its caller cancelled is an error too.
pub struct Generation {
    provider: InferenceProvider,
    model: String,
    begun: Instant,
    ending: (Outcome, Counts),
}

impl Generation {
    /// A generation of `model`, of `provider`, from now.
    pub fn begun(provider: InferenceProvider, model: &str) -> Generation {
        Generation {
            provider,
            model: model.to_owned(),
            begun: Instant::now(),
            ending: (Outcome::Error, Counts::default()),
        }
    }

    /// Count the generation as having ended so, with the tokens its provider
    /// reported. A count the provider did not report, and a count of none,
    /// adds nothing.
    pub fn ended(mut self, outcome: Outcome, counts: Counts) {
        self.ending = (outcome, counts);
    }
}

impl Drop for Generation {
    fn drop(&mut self) {
        let meter = global::meter(xynolog::telemetry::SCOPE);
        let provider = KeyValue::new("inference.provider", self.provider.as_str());
        let model = KeyValue::new("inference.model", self.model.clone());
        let (outcome, counts) = self.ending;
        let ended = [
            provider.clone(),
            model.clone(),
            KeyValue::new("inference.outcome", outcome.as_str()),
        ];
        meter.u64_counter(CALLS).build().add(1, &ended);
        meter
            .f64_histogram(DURATION)
            .with_unit("ms")
            .build()
            .record(self.begun.elapsed().as_secs_f64() * 1000.0, &ended);
        for (direction, count) in [("input", counts.input), ("output", counts.output)] {
            if let Some(count) = count.filter(|count| *count > 0) {
                meter.u64_counter(TOKENS).build().add(
                    count,
                    &[
                        provider.clone(),
                        model.clone(),
                        KeyValue::new("inference.direction", direction),
                    ],
                );
            }
        }
    }
}
