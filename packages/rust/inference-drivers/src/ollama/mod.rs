//! The Ollama driver: a model served by an Ollama, asked over its HTTP API.

use std::error::Error;

use serde_json::{Map, Value};
use xynolog::types::InferenceProvider;
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;

/// A model served by an Ollama.
pub struct OllamaInferenceClient {}

impl OllamaInferenceClient {
    /// The model `model`, served by the Ollama at `base_url`.
    ///
    /// Fails where no client can be made to send its requests with, as
    /// `requests::client` says.
    pub fn new(
        _model: &str,
        _base_url: &str,
    ) -> Result<OllamaInferenceClient, Box<dyn Error + Send + Sync>> {
        todo!()
    }
}

impl InferenceClient for OllamaInferenceClient {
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
