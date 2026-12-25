//! A client several holders share says and does what the one behind it does.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use xynolog::types::{InferenceLimits, InferenceProvider};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{InferenceError, StructuredUnsupportedError};

/// A client that answers with what it was asked.
struct Echo;

impl InferenceClient for Echo {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Together
    }

    fn model_id(&self) -> &str {
        "an-echo"
    }

    fn max_concurrency(&self) -> usize {
        7
    }

    fn verify_detection_yield(&self) -> bool {
        true
    }

    fn sends_temperature(&self) -> bool {
        false
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        Ok(Limits {
            wire: InferenceLimits {
                accepts_temperature: None,
                ..InferenceLimits::new(8192, 1024)
            },
            output_tokens_per_hour: Some(5),
        })
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        Err(StructuredUnsupportedError::new("an echo holds nothing".to_owned()).into())
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        Ok(InferenceResponse {
            text: format!("{prompt} {max_tokens} {temperature}"),
            stop_reason: "end_turn".to_owned(),
            usage: None,
        })
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        Ok(StructuredResponse {
            items: vec![json!([prompt, max_tokens, temperature, element_schema])],
            stop_reason: "end_turn".to_owned(),
            usage: None,
        })
    }
}

/// What `client` says of itself, and what it answers.
async fn heard(client: impl InferenceClient) -> String {
    let element = Map::from_iter([("type".to_owned(), json!("object"))]);
    let heard = (
        client.provider(),
        client.model_id().to_owned(),
        client.max_concurrency(),
        client.verify_detection_yield(),
        client.sends_temperature(),
        client.limits().await.expect("its limits"),
        client.holds_to_a_schema().await.expect_err("no schema"),
        client
            .generate_text("asked", 100, 0.5)
            .await
            .expect("a text"),
        client
            .generate_structured("asked", 200, 0.25, &element)
            .await
            .expect("items"),
    );
    format!("{heard:?}")
}

#[tokio::test]
async fn a_shared_client_is_the_client_it_shares() {
    assert_eq!(heard(Arc::new(Echo)).await, heard(Echo).await);
}
