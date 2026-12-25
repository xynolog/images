//! A client that asks no provider: it answers from the replies it is
//! given, and keeps the calls made of it. For tests.

use std::sync::Mutex;

use serde_json::{Map, Value};
use xynolog::types::InferenceProvider;
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_inference::structured::read_array;

/// The replies a mock answers from, in order: at least one, and each with
/// why the model is to have stopped there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replies {
    each: Vec<(String, String)>,
}

impl Replies {
    /// `text`, which the model stopped at for `stop_reason`, alone.
    pub fn of(text: impl Into<String>, stop_reason: impl Into<String>) -> Replies {
        Replies {
            each: vec![(text.into(), stop_reason.into())],
        }
    }

    /// These replies, and after them `text`, stopped at for `stop_reason`.
    pub fn then(mut self, text: impl Into<String>, stop_reason: impl Into<String>) -> Replies {
        self.each.push((text.into(), stop_reason.into()));
        self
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

/// The replies a mock answers from, the next it gives, and the calls made
/// of it.
struct Kept {
    replies: Replies,
    next: usize,
    calls: Vec<Call>,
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
    kept: Mutex<Kept>,
}

impl MockInferenceClient {
    pub fn new(replies: Replies, limits: Limits) -> MockInferenceClient {
        MockInferenceClient {
            limits,
            kept: Mutex::new(Kept {
                replies,
                next: 0,
                calls: Vec::new(),
            }),
        }
    }

    /// Every call made, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.kept().calls.clone()
    }

    /// Answer from `replies` from now on, beginning with the first. The
    /// calls already made are kept.
    pub fn set_replies(&self, replies: Replies) {
        let mut kept = self.kept();
        kept.replies = replies;
        kept.next = 0;
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept
            .lock()
            .expect("no holder of the mock's lock panicked")
    }

    /// The reply to `call`, which is kept.
    async fn answer(&self, call: Call) -> (String, String) {
        // A real driver waits on its provider, so a caller dropped while it waits is dropped inside the call. This
        // has nothing to wait on, and gives the runtime one turn so that the same is true of it.
        tokio::task::yield_now().await;
        let mut kept = self.kept();
        kept.calls.push(call);
        let reply = kept.replies.each[kept.next].clone();
        if kept.next + 1 < kept.replies.each.len() {
            kept.next += 1;
        }
        reply
    }
}

impl InferenceClient for MockInferenceClient {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        "mock-model"
    }

    // One at a time: a test's replies are then taken in the order its calls are made.
    fn max_concurrency(&self) -> usize {
        1
    }

    // A count asked of the model would take a reply off the list. A test of the verifier is a test of another client.
    fn verify_detection_yield(&self) -> bool {
        false
    }

    fn sends_temperature(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        Ok(self.limits.clone())
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        Ok(())
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        let call = Call {
            prompt: prompt.to_owned(),
            max_tokens,
            temperature,
            element_schema: None,
        };
        let (text, stop_reason) = self.answer(call).await;
        Ok(InferenceResponse {
            text,
            stop_reason,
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
        let call = Call {
            prompt: prompt.to_owned(),
            max_tokens,
            temperature,
            element_schema: Some(element_schema.clone()),
        };
        let (text, stop_reason) = self.answer(call).await;
        let items = read_array(&text, &stop_reason)?;
        Ok(StructuredResponse {
            items,
            stop_reason,
            usage: None,
        })
    }
}
