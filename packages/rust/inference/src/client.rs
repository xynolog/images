//! The client every driver is, as a service asks a model something, and
//! what it answers.

use std::future::Future;
use std::sync::Arc;

use serde_json::{Map, Value};
use xynolog::types::{self, InferenceProvider};

use crate::error::InferenceError;

/// What a call cost, as the provider counted it. It is never estimated
/// here.
///
/// Where a provider reports no counts an answer carries `None` in its place:
/// not known is to be read as not known, and no guess stands in for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// A model's text, and why it stopped: `end_turn`, `max_tokens`,
/// `stop_sequence`, or another word of the provider's.
#[derive(Debug, Clone, PartialEq)]
pub struct InferenceResponse {
    pub text: String,
    pub stop_reason: String,
    pub usage: Option<TokenUsage>,
}

/// A structured generation's result: the elements the model wrote, as
/// parsed, and why it stopped.
///
/// `items` is always the array. There is no value that means "here is text
/// that could not be read": a driver that cannot deliver the array fails, so
/// a failure is never taken for an empty result. A caller reads
/// `stop_reason` too: `max_tokens` is a reply that was cut off, which is
/// lost data and not fewer items.
///
/// Nothing here checks an element against the schema it was asked with. The
/// caller keeps its own check of each element beside the schema it states.
#[derive(Debug, Clone, PartialEq)]
pub struct StructuredResponse {
    pub items: Vec<Value>,
    pub stop_reason: String,
    pub usage: Option<TokenUsage>,
}

/// A model's ceilings, as its provider states them, and the provider's own
/// rate.
///
/// `wire` is what the wire carries of them (Protocol's `InferenceLimits`),
/// and a limits report sends it as it is. `context_tokens` is the most the
/// model reads, which is its context window where nothing says it reads
/// less, and `max_output_tokens` the most it writes. A provider
/// that states one window shared by what is read and what is written (Ollama)
/// gives it as both: `max_output_tokens == context_tokens` says the window is
/// shared. `accepts_temperature` is `None` where the driver makes no claim:
/// only `false` says the model refuses a caller's temperature.
///
/// `output_tokens_per_hour` is the provider's own worst-case rate, where it
/// states one, and has no reader on the wire: a caller with a deadline of
/// its own works out from it how much to ask for. `None` is a provider whose
/// rate cannot be known beforehand (Ollama: the hardware is the operator's).
/// It does not mean a call has no bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub wire: types::InferenceLimits,
    pub output_tokens_per_hour: Option<u64>,
}

/// One provider's model, as a service asks things of it.
///
/// **What a call fails with** is part of this, so a caller tells failures
/// apart without knowing its provider: `InferenceError`'s variants say
/// which.
///
/// **Cancelling.** No method takes a signal. A call is cancelled by
/// dropping the future that makes it: the request to the provider is torn
/// down with it. What a driver learns once for every caller (its limits) is
/// not one caller's to end: a caller dropped while it waits for that leaves
/// at once, and the others still get it (`crate::once::Once`).
///
/// Code outside the drivers implements it too: a service's tests hand their
/// own clients to the service's logic where the factory's go.
pub trait InferenceClient: Send + Sync {
    /// The provider, as the protocol names it and a knowledge base's config
    /// has it.
    fn provider(&self) -> InferenceProvider;

    /// The model asked, as the provider names it.
    fn model_id(&self) -> &str;

    /// How many independent calls a caller should run at once against this
    /// provider.
    ///
    /// It is the provider's to state, and has no value that is right for all
    /// of them. A hosted API whose rate limit is far above one job's use has
    /// room, and more than one call at once is faster. One local model has
    /// none: its speed is its hardware's, calls made at once only queue, and
    /// each holds memory.
    fn max_concurrency(&self) -> usize;

    /// Whether a detection's extractions are to be checked against a count
    /// the model is asked for.
    ///
    /// True of every real provider: an extraction that finds under half of
    /// what is counted has quietly lost its yield. It is stated here because
    /// a worker does nothing by provider: what differs between providers is
    /// said by the client.
    fn verify_detection_yield(&self) -> bool;

    /// Whether the request for a generation carries the temperature its
    /// caller states, known with nothing asked of the provider.
    ///
    /// Not where the model refuses one, or is not known to take one: what the
    /// caller states is then said to nobody. It is stated here because a
    /// service that says what it did a thing with does nothing by provider.
    fn sends_temperature(&self) -> bool;

    /// The model's ceilings, asked of the provider at the first call and
    /// kept.
    ///
    /// A discovery that fails is not kept, and the next call asks again. It
    /// fails when the ceilings cannot be learned, and there is no guessed
    /// value to fall back on: `ProviderStatus` when the provider refused with
    /// an HTTP status (a wrong key, a model the provider does not have, a
    /// provider that is overloaded), `ProviderUnanswered` when nothing
    /// answered (a provider that cannot be reached, a connection that ended),
    /// and `LimitsUnstated` when the answer did not state them.
    fn limits(&self) -> impl Future<Output = Result<Limits, InferenceError>> + Send;

    /// Whether the model holds a reply to a schema, known with no generation
    /// asked for: nothing where it does, so that a service can learn at its
    /// start that a model it needs arrays of can answer none.
    ///
    /// A model not known to hold one fails as `StructuredUnsupported`, as
    /// `generate_structured` does of it. Any other failure is one of learning
    /// it, as `limits` fails: it says nothing of the model, it is not kept,
    /// and the next call asks again.
    fn holds_to_a_schema(&self) -> impl Future<Output = Result<(), InferenceError>> + Send;

    /// The model's answer to `prompt`, in at most `max_tokens` tokens: its
    /// text, why it stopped, and what it cost.
    ///
    /// A prompt and budget together over the model's window fail as
    /// `OverWindow`, and no generation is asked for, where the provider would
    /// not refuse them itself.
    fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> impl Future<Output = Result<InferenceResponse, InferenceError>> + Send;

    /// A JSON array whose elements the provider held to `element_schema`,
    /// as parsed values.
    ///
    /// `element_schema` is the JSON Schema of one element, and nothing built
    /// around it. Keep to what every provider holds a reply to: objects,
    /// `string`, `number`, `boolean` and `null`, an `enum` of text or of
    /// numbers, `required`, and `additionalProperties: false`.
    ///
    /// The answer is the array or a failure. A reply that is not valid JSON,
    /// or is JSON and not an array, fails as `StructuredRead`. It is never an
    /// empty array in the reply's place. A model not known to hold a reply to
    /// a schema fails as `StructuredUnsupported`, and no generation is asked
    /// for.
    fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> impl Future<Output = Result<StructuredResponse, InferenceError>> + Send;
}

/// A client several holders share: what the one behind it says and does.
impl<Client: InferenceClient> InferenceClient for Arc<Client> {
    fn provider(&self) -> InferenceProvider {
        (**self).provider()
    }

    fn model_id(&self) -> &str {
        (**self).model_id()
    }

    fn max_concurrency(&self) -> usize {
        (**self).max_concurrency()
    }

    fn verify_detection_yield(&self) -> bool {
        (**self).verify_detection_yield()
    }

    fn sends_temperature(&self) -> bool {
        (**self).sends_temperature()
    }

    fn limits(&self) -> impl Future<Output = Result<Limits, InferenceError>> + Send {
        (**self).limits()
    }

    fn holds_to_a_schema(&self) -> impl Future<Output = Result<(), InferenceError>> + Send {
        (**self).holds_to_a_schema()
    }

    fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> impl Future<Output = Result<InferenceResponse, InferenceError>> + Send {
        (**self).generate_text(prompt, max_tokens, temperature)
    }

    fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> impl Future<Output = Result<StructuredResponse, InferenceError>> + Send {
        (**self).generate_structured(prompt, max_tokens, temperature, element_schema)
    }
}
