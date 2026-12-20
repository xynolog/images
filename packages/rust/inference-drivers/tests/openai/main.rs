//! The OpenAI driver, against a Responses API these tests play over HTTP
//! (`test_openai.py`): what Protocol's `inference/driver-cases` does not
//! state of it. The table's own cases, which hold each request and what is
//! made of each answer, are run by `tests/driver_cases`.
//!
//! No test reaches a provider or holds a key of one.

#![cfg(feature = "openai")]

mod answers;
mod api;
mod catalogue;
mod requests;
mod waits;

#[path = "../support/clock.rs"]
mod clock;
#[allow(dead_code)]
#[path = "../support/stand_in.rs"]
mod stand_in;

use xynolog_inference::catalogue::ModelFacts;
use xynolog_inference::client::{InferenceClient, InferenceResponse, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::openai::OpenAiInferenceClient;

use api::OpenAi;
use stand_in::element;

const MODEL: &str = "gpt-x";
/// No key of any provider's.
const PLAYED_KEY: &str = "played";

/// What a catalogue says of a model that holds a reply to a schema, takes a
/// temperature, and whose reasoning nothing sets.
fn facts() -> ModelFacts {
    ModelFacts {
        context_tokens: 128_000,
        max_output_tokens: 16_384,
        accepts_temperature: Some(true),
        structured_output: Some(true),
        thinking_off: false,
        efforts: Vec::new(),
        least_budget: None,
    }
}

/// The driver of `MODEL`, asking the stand-in.
fn driver(played: &OpenAi) -> OpenAiInferenceClient {
    keyed(played, PLAYED_KEY)
}

/// The driver of `MODEL`, asking the stand-in with the key `api_key`.
fn keyed(played: &OpenAi, api_key: &str) -> OpenAiInferenceClient {
    OpenAiInferenceClient::new(MODEL, &played.origin, api_key, &facts()).expect("a client is made")
}

async fn text(client: &OpenAiInferenceClient) -> Result<InferenceResponse, InferenceError> {
    client.generate_text("p", 100, 0.0).await
}

async fn structured(client: &OpenAiInferenceClient) -> Result<StructuredResponse, InferenceError> {
    client.generate_structured("p", 100, 0.0, &element()).await
}
