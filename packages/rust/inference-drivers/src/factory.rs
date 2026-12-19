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
//! service that asked carries. A process that can make no client to send
//! requests with is refused one too, in words of this factory's own, which
//! Protocol has no row for.

use std::error::Error;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, LazyLock};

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

#[cfg(feature = "anthropic")]
use crate::anthropic::AnthropicInferenceClient;
#[cfg(feature = "ollama")]
use crate::ollama::OllamaInferenceClient;

/// Why no client was made of an engine.
#[derive(Debug, Clone)]
pub enum FactoryError {
    /// The engine names a provider that always takes a key, and none was
    /// given.
    KeyRequired(InferenceProvider),
    /// The engine names a provider whose driver this build was made
    /// without: the feature of the provider's name is off.
    FeatureOff(InferenceProvider),
    /// The engine names a provider this implementation makes no client of.
    NotMade(InferenceProvider),
    /// The process can make no client to send the provider's requests with:
    /// it installed no crypto provider, or the machine has no certificates
    /// to trust. `cause` says which, and is the failure's source.
    Unready {
        provider: InferenceProvider,
        // Shared, not boxed: a refusal is Clone.
        cause: Arc<dyn Error + Send + Sync>,
    },
}

impl fmt::Display for FactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&match self {
            FactoryError::KeyRequired(provider) => {
                worker_messages_factory_key_required(&keys(*provider).called)
            }
            FactoryError::FeatureOff(provider) | FactoryError::NotMade(provider) => {
                worker_messages_factory_not_made(provider.as_str())
            }
            FactoryError::Unready { provider, .. } => {
                format!(
                    "no client can be made to ask {} with",
                    keys(*provider).called
                )
            }
        })
    }
}

impl Error for FactoryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            FactoryError::Unready { cause, .. } => Some(&**cause),
            FactoryError::KeyRequired(_)
            | FactoryError::FeatureOff(_)
            | FactoryError::NotMade(_) => None,
        }
    }
}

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
pub enum InferenceDriver {
    #[cfg(feature = "anthropic")]
    Anthropic(AnthropicInferenceClient),
    #[cfg(feature = "ollama")]
    Ollama(OllamaInferenceClient),
}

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
    // A build with no feature on makes no client, and reads no address. No provider that reads the catalogue is made yet.
    let _ = (base_url, catalogue);
    let api_key = api_key.filter(|key| !key.trim().is_empty());
    if keys(engine.provider).key == InferenceProviderKeysProvidersValueKey::Always
        && api_key.is_none()
    {
        return Err(FactoryError::KeyRequired(engine.provider));
    }
    match engine.provider {
        #[cfg(feature = "anthropic")]
        InferenceProvider::Anthropic => {
            let api_key = api_key.ok_or(FactoryError::KeyRequired(engine.provider))?;
            AnthropicInferenceClient::new(&engine.model, base_url, api_key)
                .map(InferenceDriver::Anthropic)
                .map_err(|cause| FactoryError::Unready {
                    provider: engine.provider,
                    cause: cause.into(),
                })
        }
        #[cfg(not(feature = "anthropic"))]
        InferenceProvider::Anthropic => Err(FactoryError::FeatureOff(engine.provider)),
        #[cfg(feature = "ollama")]
        InferenceProvider::Ollama => OllamaInferenceClient::new(&engine.model, base_url)
            .map(InferenceDriver::Ollama)
            .map_err(|cause| FactoryError::Unready {
                provider: engine.provider,
                cause: cause.into(),
            }),
        #[cfg(not(feature = "ollama"))]
        InferenceProvider::Ollama => Err(FactoryError::FeatureOff(engine.provider)),
        InferenceProvider::Google
        | InferenceProvider::Llamacpp
        | InferenceProvider::Openai
        | InferenceProvider::Together
        | InferenceProvider::Vllm => Err(FactoryError::NotMade(engine.provider)),
    }
}

// A build that makes no provider's client has none to hand a generation to.
#[cfg_attr(
    not(any(feature = "ollama", feature = "anthropic")),
    allow(unused_variables)
)]
impl InferenceClient for InferenceDriver {
    fn provider(&self) -> InferenceProvider {
        match *self {
            #[cfg(feature = "anthropic")]
            InferenceDriver::Anthropic(ref client) => client.provider(),
            #[cfg(feature = "ollama")]
            InferenceDriver::Ollama(ref client) => client.provider(),
        }
    }

    fn model_id(&self) -> &str {
        match *self {
            #[cfg(feature = "anthropic")]
            InferenceDriver::Anthropic(ref client) => client.model_id(),
            #[cfg(feature = "ollama")]
            InferenceDriver::Ollama(ref client) => client.model_id(),
        }
    }

    fn max_concurrency(&self) -> usize {
        match *self {
            #[cfg(feature = "anthropic")]
            InferenceDriver::Anthropic(ref client) => client.max_concurrency(),
            #[cfg(feature = "ollama")]
            InferenceDriver::Ollama(ref client) => client.max_concurrency(),
        }
    }

    fn verify_detection_yield(&self) -> bool {
        match *self {
            #[cfg(feature = "anthropic")]
            InferenceDriver::Anthropic(ref client) => client.verify_detection_yield(),
            #[cfg(feature = "ollama")]
            InferenceDriver::Ollama(ref client) => client.verify_detection_yield(),
        }
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        match *self {
            #[cfg(feature = "anthropic")]
            InferenceDriver::Anthropic(ref client) => client.limits().await,
            #[cfg(feature = "ollama")]
            InferenceDriver::Ollama(ref client) => client.limits().await,
        }
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        match *self {
            #[cfg(feature = "anthropic")]
            InferenceDriver::Anthropic(ref client) => {
                client.generate_text(prompt, max_tokens, temperature).await
            }
            #[cfg(feature = "ollama")]
            InferenceDriver::Ollama(ref client) => {
                client.generate_text(prompt, max_tokens, temperature).await
            }
        }
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        match *self {
            #[cfg(feature = "anthropic")]
            InferenceDriver::Anthropic(ref client) => {
                client
                    .generate_structured(prompt, max_tokens, temperature, element_schema)
                    .await
            }
            #[cfg(feature = "ollama")]
            InferenceDriver::Ollama(ref client) => {
                client
                    .generate_structured(prompt, max_tokens, temperature, element_schema)
                    .await
            }
        }
    }
}
