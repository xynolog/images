//! The Together driver, against an API these tests play over HTTP: what
//! Protocol's `inference/driver-cases` does not state of it. The table's own
//! cases, which hold each request and what is made of each answer, are run by
//! `tests/driver_cases`, and so is what is so of every provider a model
//! catalogue tells of.
//!
//! No test reaches a provider or holds a key of one.

#![cfg(feature = "together")]

mod answers;
mod api;
mod catalogue;
mod limits;

#[allow(dead_code)]
#[path = "../support/stand_in.rs"]
mod stand_in;

use xynolog_inference::catalogue::ModelFacts;
use xynolog_inference::client::{InferenceClient, InferenceResponse, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::together::TogetherInferenceClient;

use api::{LISTED, Together};
use stand_in::element;

/// No key of any provider's.
const PLAYED_KEY: &str = "played";

/// What a catalogue says of a model that holds a reply to a schema, takes a
/// temperature, and whose thinking nothing sets.
fn facts() -> ModelFacts {
    ModelFacts {
        context_tokens: 262_144,
        max_input_tokens: None,
        max_output_tokens: 16_384,
        accepts_temperature: Some(true),
        structured_output: Some(true),
        thinking_off: false,
        efforts: Vec::new(),
        least_budget: None,
    }
}

/// The driver of the model the stand-in lists, asking the stand-in.
fn driver(played: &Together) -> TogetherInferenceClient {
    TogetherInferenceClient::new(LISTED, &played.origin, PLAYED_KEY, &facts())
        .expect("a client is made")
}

async fn text(client: &TogetherInferenceClient) -> Result<InferenceResponse, InferenceError> {
    client.generate_text("p", 100, 0.0).await
}

async fn structured(
    client: &TogetherInferenceClient,
) -> Result<StructuredResponse, InferenceError> {
    client.generate_structured("p", 100, 0.0, &element()).await
}
