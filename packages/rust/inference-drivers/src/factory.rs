//! The client of the provider an engine names.
//!
//! An engine states a provider and a model, as Protocol's `Engine`. Beside
//! it a service's document states the address of the provider's API, the
//! variable that holds its key, and the model catalogue. A secret is never in
//! the document: whoever reads the environment hands the key's value here.
//!
//! A provider that always takes a key, as Protocol's provider-keys table
//! says, is refused without one, before anything else is asked of the
//! engine. A provider this implementation makes no client of is refused by
//! its name, and so is one whose driver this build was made without, by
//! turning off the feature of the provider's name. A refusal is a kind, in
//! the words of Protocol's `factory` row, which the refusal to start of the
//! service that asked carries.

use std::fmt;
use std::path::Path;
use std::sync::LazyLock;

use serde_json::{Map, Value};
use xynolog::service_tables;
use xynolog::service_texts::{
    worker_messages_factory_key_required, worker_messages_factory_not_made,
};
use xynolog::types::{
    Engine, InferenceProvider, InferenceProviderKeys, InferenceProviderKeysProvidersValue,
    InferenceProviderKeysProvidersValueKey,
};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;

/// Why no client was made of an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FactoryError {
    /// The engine names a provider that always takes a key, and none was
    /// given.
    KeyRequired(InferenceProvider),
    /// The engine names a provider whose driver this build was made
    /// without: the feature of the provider's name is off.
    FeatureOff(InferenceProvider),
    /// The engine names a provider this implementation makes no client of.
    NotMade(InferenceProvider),
}

impl fmt::Display for FactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&match *self {
            FactoryError::KeyRequired(provider) => {
                worker_messages_factory_key_required(&keys(provider).called)
            }
            FactoryError::FeatureOff(provider) | FactoryError::NotMade(provider) => {
                worker_messages_factory_not_made(provider.as_str())
            }
        })
    }
}

impl std::error::Error for FactoryError {}

/// Whether `provider` takes a key, and what it is called, as Protocol's
/// provider-keys table says.
fn keys(provider: InferenceProvider) -> &'static InferenceProviderKeysProvidersValue {
    static KEYS: LazyLock<InferenceProviderKeys> = LazyLock::new(|| {
        service_tables::inference_provider_keys()
            .expect("the SDK embeds Protocol's provider-keys table, which reads as its type")
    });
    KEYS.providers.get(provider.as_str()).unwrap_or_else(|| {
        panic!(
            "Protocol's provider-keys table names every provider, and not {}",
            provider.as_str()
        )
    })
}

/// The client of an engine's provider: the one type a service holds,
/// whichever provider each of its engines names.
pub enum InferenceDriver {}

/// The client of `engine`'s provider, for its model, reached at `base_url`.
///
/// `api_key` is the value of the variable the engine's `apiKeyEnv` names,
/// and `None` where it names none: one that is empty or only white space is
/// no key either. `catalogue` is the path of the model catalogue the
/// document names, and `None` where it names none.
pub fn create_inference_client(
    engine: &Engine,
    base_url: &str,
    api_key: Option<&str>,
    catalogue: Option<&Path>,
) -> Result<InferenceDriver, FactoryError> {
    // No provider's client is made yet, so neither of these is read.
    let _ = (base_url, catalogue);
    let given = api_key.is_some_and(|key| !key.trim().is_empty());
    if keys(engine.provider).key == InferenceProviderKeysProvidersValueKey::Always && !given {
        return Err(FactoryError::KeyRequired(engine.provider));
    }
    match engine.provider {
        #[cfg(feature = "anthropic")]
        InferenceProvider::Anthropic => Err(FactoryError::NotMade(engine.provider)),
        #[cfg(not(feature = "anthropic"))]
        InferenceProvider::Anthropic => Err(FactoryError::FeatureOff(engine.provider)),
        #[cfg(feature = "ollama")]
        InferenceProvider::Ollama => Err(FactoryError::NotMade(engine.provider)),
        #[cfg(not(feature = "ollama"))]
        InferenceProvider::Ollama => Err(FactoryError::FeatureOff(engine.provider)),
        InferenceProvider::Google
        | InferenceProvider::Llamacpp
        | InferenceProvider::Openai
        | InferenceProvider::Together
        | InferenceProvider::Vllm => Err(FactoryError::NotMade(engine.provider)),
    }
}

impl InferenceClient for InferenceDriver {
    fn provider(&self) -> InferenceProvider {
        match *self {}
    }

    fn model_id(&self) -> &str {
        match *self {}
    }

    fn max_concurrency(&self) -> usize {
        match *self {}
    }

    fn verify_detection_yield(&self) -> bool {
        match *self {}
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        match *self {}
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        match *self {}
    }

    async fn generate_structured(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
        _element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        match *self {}
    }
}
