//! What a Librarian that starts learns of its two models: whether each
//! holds a reply to a schema (protocol/contract/LIBRARIAN.md § Boot).
//!
//! The clock is tokio's, paused: a wait that runs out takes no time, and an
//! instant is exact.

use serde_json::{Map, Value};
use tokio::time::Instant;
use xynolog::service_texts::librarian_messages_boot_schema_unheld;
use xynolog::timing::INFERENCE_SCHEMA_TIMEOUT;
use xynolog::types::InferenceProvider;
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{InferenceError, StructuredReadError, StructuredUnsupportedError};
use xynolog_librarian_answers::schemas::both_hold_to_a_schema;
use xynolog_logging::testing::logging;

/// What a provider says of whether its model holds a reply to a schema.
enum Says {
    Yes,
    No,
    /// It fails to say.
    Fails,
    /// It never answers.
    Nothing,
}

/// A model that is asked that, and nothing else.
struct Of(&'static str, Says);

impl InferenceClient for Of {
    fn provider(&self) -> InferenceProvider {
        unreachable!("no provider is asked for")
    }

    fn model_id(&self) -> &str {
        self.0
    }

    fn max_concurrency(&self) -> usize {
        unreachable!("no generation is asked for")
    }

    fn verify_detection_yield(&self) -> bool {
        unreachable!("nothing is detected")
    }

    fn sends_temperature(&self) -> bool {
        unreachable!("nothing is said of a temperature")
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        unreachable!("no limits are asked for")
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        match self.1 {
            Says::Yes => Ok(()),
            Says::No => Err(StructuredUnsupportedError::new(unheld(self.0)).into()),
            Says::Fails => Err(StructuredReadError::new("the provider is away", "unknown").into()),
            Says::Nothing => std::future::pending().await,
        }
    }

    async fn generate_text(
        &self,
        _: &str,
        _: u64,
        _: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        unreachable!("no generation is asked for")
    }

    async fn generate_structured(
        &self,
        _: &str,
        _: u64,
        _: f64,
        _: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        unreachable!("no generation is asked for")
    }
}

/// What a driver says of a model that does not hold one.
fn unheld(model: &str) -> String {
    format!("{model} holds no schema")
}

fn refused(actor: &str, model: &str) -> Result<(), String> {
    Err(librarian_messages_boot_schema_unheld(
        actor,
        model,
        &unheld(model),
    ))
}

#[tokio::test(start_paused = true)]
async fn two_models_that_hold_one_are_started_on_at_once() {
    let began = Instant::now();
    let held = both_hold_to_a_schema(&Of("m", Says::Yes), &Of("g", Says::Yes)).await;
    assert_eq!(held, Ok(()));
    assert_eq!(began.elapsed(), std::time::Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_model_that_holds_none_is_refused_by_its_actor_and_the_matchers_first() {
    for (matcher, gatherer, outcome) in [
        (Says::No, Says::Yes, refused("matcher", "m")),
        (Says::Yes, Says::No, refused("gatherer", "g")),
        (Says::No, Says::No, refused("matcher", "m")),
        (Says::Nothing, Says::No, refused("gatherer", "g")),
        (Says::No, Says::Fails, refused("matcher", "m")),
    ] {
        let held = both_hold_to_a_schema(&Of("m", matcher), &Of("g", gatherer)).await;
        assert_eq!(held, outcome);
    }
}

#[tokio::test(start_paused = true)]
async fn one_whose_provider_fails_to_say_is_started_on_and_it_is_said() {
    logging();
    let began = Instant::now();
    let held = both_hold_to_a_schema(&Of("m", Says::Yes), &Of("g", Says::Fails)).await;
    assert_eq!(held, Ok(()));
    assert_eq!(began.elapsed(), std::time::Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn both_are_asked_at_once_and_waited_for_no_longer_than_the_bound() {
    logging();
    let began = Instant::now();
    let held = both_hold_to_a_schema(&Of("m", Says::Nothing), &Of("g", Says::Nothing)).await;
    assert_eq!(held, Ok(()));
    assert_eq!(began.elapsed(), INFERENCE_SCHEMA_TIMEOUT);
}
