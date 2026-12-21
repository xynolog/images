//! The Google driver, against a Gemini API these tests play over HTTP: what
//! Protocol's `inference/driver-cases` does not state of it. The table's own
//! cases, which hold each request and what is made of each answer, are run by
//! `tests/driver_cases`, and so is what is so of every provider a model
//! catalogue tells of.
//!
//! No test reaches a provider or holds a key of one.

#![cfg(feature = "google")]

mod answers;
mod api;
mod catalogue;
mod limits;
mod requests;

#[allow(dead_code)]
#[path = "../support/stand_in.rs"]
mod stand_in;

use xynolog::types::InferenceProvider;
use xynolog_inference::catalogue::ModelFacts;
use xynolog_inference::client::{InferenceClient, InferenceResponse, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::google::GoogleInferenceClient;

use api::Google;
use stand_in::element;

const MODEL: &str = "gemini-x";
/// No key of any provider's.
const PLAYED_KEY: &str = "played";

/// What a catalogue says of a model that holds a reply to a schema, takes a
/// temperature, and whose thinking nothing sets. Its limits are none that
/// the stand-in states: no test may see them answered.
fn facts() -> ModelFacts {
    ModelFacts {
        context_tokens: 999_999,
        max_input_tokens: None,
        max_output_tokens: 9_999,
        accepts_temperature: Some(true),
        structured_output: Some(true),
        thinking_off: false,
        efforts: Vec::new(),
        least_budget: None,
    }
}

/// The driver of `MODEL`, asking the stand-in.
fn driver(played: &Google) -> GoogleInferenceClient {
    told_of(played, &facts())
}

/// The driver of `MODEL`, of which the catalogue says `facts`.
fn told_of(played: &Google, facts: &ModelFacts) -> GoogleInferenceClient {
    GoogleInferenceClient::new(MODEL, &played.origin, PLAYED_KEY, facts).expect("a client is made")
}

async fn text(client: &GoogleInferenceClient) -> Result<InferenceResponse, InferenceError> {
    client.generate_text("p", 100, 0.0).await
}

async fn structured(client: &GoogleInferenceClient) -> Result<StructuredResponse, InferenceError> {
    client.generate_structured("p", 100, 0.0, &element()).await
}

#[tokio::test]
async fn it_says_it_is_googles_asked_four_calls_at_once_and_counted() {
    let played = Google::stood_in().await;
    let client = driver(&played);
    assert_eq!(client.provider(), InferenceProvider::Google);
    assert_eq!(client.model_id(), MODEL);
    assert_eq!(client.max_concurrency(), 4);
    assert!(client.verify_detection_yield());
}
