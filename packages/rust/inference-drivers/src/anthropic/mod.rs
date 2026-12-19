//! The Anthropic driver: a Claude model, asked over Anthropic's HTTP API.

use serde_json::{Map, Value};
use xynolog::types::InferenceProvider;
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;

/// A model of Anthropic's, asked with a key.
pub struct AnthropicInferenceClient {}

impl AnthropicInferenceClient {
    /// The model `model` of the Anthropic API at `base_url`, asked with
    /// `api_key`.
    pub fn new(_model: &str, _base_url: &str, _api_key: &str) -> AnthropicInferenceClient {
        todo!()
    }
}

impl InferenceClient for AnthropicInferenceClient {
    fn provider(&self) -> InferenceProvider {
        todo!()
    }

    fn model_id(&self) -> &str {
        todo!()
    }

    fn max_concurrency(&self) -> usize {
        todo!()
    }

    fn verify_detection_yield(&self) -> bool {
        todo!()
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        todo!()
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        todo!()
    }

    async fn generate_structured(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
        _element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        todo!()
    }
}
