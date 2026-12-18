//! A client that asks no provider: it answers from the replies it is
//! given, and keeps the calls made of it. For tests.

use serde_json::{Map, Value};
use xynolog::types::InferenceProvider;
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;

/// The replies a mock answers from, in order: at least one, and each with
/// why the model is to have stopped there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replies {
    each: Vec<(String, String)>,
}

impl Replies {
    /// `text`, which the model stopped at for `stop_reason`, alone.
    pub fn of(text: impl Into<String>, stop_reason: impl Into<String>) -> Replies {
        let _ = (text.into(), stop_reason.into());
        todo!()
    }

    /// These replies, and after them `text`, stopped at for `stop_reason`.
    pub fn then(self, text: impl Into<String>, stop_reason: impl Into<String>) -> Replies {
        let _ = (self.each, text.into(), stop_reason.into());
        todo!()
    }
}

/// One call, as it was made. `element_schema` is `None` for a call that
/// asked for plain text.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub prompt: String,
    pub max_tokens: u64,
    pub temperature: f64,
    pub element_schema: Option<Map<String, Value>>,
}

/// Answers each call with the next of its replies, and with the last of
/// them once they are used up.
///
/// `limits()` answers the limits it was made with. `calls()` is every call
/// made, in order. It says it is Ollama's `mock-model`: a client is of a
/// provider the protocol names, and the protocol names no mock.
///
/// A structured call reads its reply as a driver reads a provider's: a reply
/// that is not a JSON array fails as `StructuredRead`, so a test asks for
/// that failure by giving such a reply. No call counts tokens.
pub struct MockInferenceClient {
    limits: Limits,
}

impl MockInferenceClient {
    pub fn new(replies: Replies, limits: Limits) -> MockInferenceClient {
        let _ = (replies, limits);
        todo!()
    }

    /// Every call made, in order.
    pub fn calls(&self) -> Vec<Call> {
        todo!()
    }

    /// Answer from `replies` from now on, beginning with the first. The
    /// calls already made are kept.
    pub fn set_replies(&self, replies: Replies) {
        let _ = replies;
        todo!()
    }
}

impl InferenceClient for MockInferenceClient {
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
        let _ = &self.limits;
        todo!()
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        let _ = (prompt, max_tokens, temperature);
        todo!()
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        let _ = (prompt, max_tokens, temperature, element_schema);
        todo!()
    }
}
