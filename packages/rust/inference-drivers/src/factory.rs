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
//! turning off the feature of the provider's name. A provider whose API does
//! not say how a model is to be asked is made a client with what the model
//! catalogue says of it, and refused one where the catalogue does not say. No
//! other provider has the catalogue read. A refusal is a kind, in the words
//! of Protocol's `factory` row, which the refusal to start of the service
//! that asked carries. A process that can make no client to send requests
//! with is refused one too.

use std::error::Error;
use std::fmt;
use std::path::Path;

use serde_json::{Map, Value};
#[cfg(feature = "google")]
use xynolog::service_texts::worker_messages_factory_effort_unsendable;
#[cfg(feature = "catalogued")]
use xynolog::service_texts::{
    worker_messages_factory_catalogue_lacks_model, worker_messages_factory_catalogue_unreadable,
};
use xynolog::service_texts::{
    worker_messages_factory_key_required, worker_messages_factory_not_made,
    worker_messages_factory_unready,
};
use xynolog::types::{Engine, InferenceProvider, InferenceProviderKeysProvidersValueKey};
#[cfg(feature = "catalogued")]
use xynolog_inference::catalogue::{Catalogue, ModelFacts, Models, read_catalogue};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;

#[cfg(feature = "anthropic")]
use crate::anthropic::AnthropicInferenceClient;
#[cfg(feature = "google")]
use crate::google::{self, GoogleInferenceClient};
use crate::keys::keys;
#[cfg(feature = "ollama")]
use crate::ollama::OllamaInferenceClient;
#[cfg(feature = "openai")]
use crate::openai::OpenAiInferenceClient;
#[cfg(feature = "together")]
use crate::together::TogetherInferenceClient;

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
    /// The model catalogue does not say how the engine's model is asked: it
    /// cannot be read, it has no such model of the provider's, or the least
    /// effort it names of the model is one the provider's API has no level
    /// for. `refusal` says which, and is the whole of the words.
    CatalogueRequired {
        provider: InferenceProvider,
        refusal: String,
    },
    /// The process can make no client to send the provider's requests with:
    /// it installed no crypto provider, or the machine has no certificates
    /// to trust. `why` says which: the refusal's words hold it, and nothing
    /// beneath them says it again.
    Unready {
        provider: InferenceProvider,
        why: String,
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
            FactoryError::CatalogueRequired { refusal, .. } => refusal.clone(),
            FactoryError::Unready { provider, why } => {
                worker_messages_factory_unready(&keys(*provider).called, why)
            }
        })
    }
}

impl Error for FactoryError {}

/// The refusal of a client of `provider` that could not be made, for
/// `cause`.
#[cfg(feature = "requests")]
fn unready(provider: InferenceProvider, cause: &(dyn Error + 'static)) -> FactoryError {
    FactoryError::Unready {
        provider,
        why: xynolog_logging::chain(cause),
    }
}

/// What the model catalogue at `path` says of the model of `engine`, one of
/// those it lists under `of_the_provider`.
#[cfg(feature = "catalogued")]
fn facts(
    engine: &Engine,
    path: &Path,
    of_the_provider: fn(Catalogue) -> Models,
) -> Result<ModelFacts, FactoryError> {
    let required = |refusal| FactoryError::CatalogueRequired {
        provider: engine.provider,
        refusal,
    };
    let catalogue = read_catalogue(path).map_err(|unread| {
        let why = xynolog_logging::chain(&unread);
        required(worker_messages_factory_catalogue_unreadable(&why))
    })?;
    let generated_at = catalogue.generated_at.clone();
    let mut models = of_the_provider(catalogue);
    models.remove(&engine.model).ok_or_else(|| {
        required(worker_messages_factory_catalogue_lacks_model(
            &generated_at,
            &engine.model,
            engine.provider.as_str(),
        ))
    })
}

/// The client of an engine's provider: the one type a service holds,
/// whichever provider each of its engines names.
pub enum InferenceDriver {
    #[cfg(feature = "anthropic")]
    Anthropic(AnthropicInferenceClient),
    #[cfg(feature = "google")]
    Google(GoogleInferenceClient),
    #[cfg(feature = "ollama")]
    Ollama(OllamaInferenceClient),
    #[cfg(feature = "openai")]
    Openai(OpenAiInferenceClient),
    #[cfg(feature = "together")]
    Together(TogetherInferenceClient),
}

/// The client of `engine`'s provider, for its model, reached at `base_url`.
///
/// `api_key` is the value of the variable the engine's `apiKeyEnv` names,
/// and `None` where it names none: one that is empty or only white space is
/// no key either. `catalogue` is the path of the model catalogue, which
/// every document states.
pub fn create_inference_client(
    engine: &Engine,
    base_url: &str,
    api_key: Option<&str>,
    catalogue: &Path,
) -> Result<InferenceDriver, FactoryError> {
    // A build whose features are off makes no client, reads no address, and has no provider that reads the catalogue.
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
                .map_err(|cause| unready(engine.provider, &*cause))
        }
        #[cfg(not(feature = "anthropic"))]
        InferenceProvider::Anthropic => Err(FactoryError::FeatureOff(engine.provider)),
        #[cfg(feature = "google")]
        InferenceProvider::Google => {
            let api_key = api_key.ok_or(FactoryError::KeyRequired(engine.provider))?;
            let facts = facts(engine, catalogue, |catalogue| catalogue.google)?;
            GoogleInferenceClient::new(&engine.model, base_url, api_key, &facts)
                .map(InferenceDriver::Google)
                .map_err(|unmade| match unmade {
                    google::Unmade::Effort(effort) => FactoryError::CatalogueRequired {
                        provider: engine.provider,
                        refusal: worker_messages_factory_effort_unsendable(
                            &effort.to_string(),
                            &engine.model,
                            &keys(engine.provider).called,
                        ),
                    },
                    google::Unmade::Client(cause) => unready(engine.provider, &*cause),
                })
        }
        #[cfg(not(feature = "google"))]
        InferenceProvider::Google => Err(FactoryError::FeatureOff(engine.provider)),
        #[cfg(feature = "ollama")]
        InferenceProvider::Ollama => OllamaInferenceClient::new(&engine.model, base_url)
            .map(InferenceDriver::Ollama)
            .map_err(|cause| unready(engine.provider, &*cause)),
        #[cfg(not(feature = "ollama"))]
        InferenceProvider::Ollama => Err(FactoryError::FeatureOff(engine.provider)),
        #[cfg(feature = "openai")]
        InferenceProvider::Openai => {
            let api_key = api_key.ok_or(FactoryError::KeyRequired(engine.provider))?;
            let facts = facts(engine, catalogue, |catalogue| catalogue.openai)?;
            OpenAiInferenceClient::new(&engine.model, base_url, api_key, &facts)
                .map(InferenceDriver::Openai)
                .map_err(|cause| unready(engine.provider, &*cause))
        }
        #[cfg(not(feature = "openai"))]
        InferenceProvider::Openai => Err(FactoryError::FeatureOff(engine.provider)),
        #[cfg(feature = "together")]
        InferenceProvider::Together => {
            let api_key = api_key.ok_or(FactoryError::KeyRequired(engine.provider))?;
            let facts = facts(engine, catalogue, |catalogue| catalogue.together)?;
            TogetherInferenceClient::new(&engine.model, base_url, api_key, &facts)
                .map(InferenceDriver::Together)
                .map_err(|cause| unready(engine.provider, &*cause))
        }
        #[cfg(not(feature = "together"))]
        InferenceProvider::Together => Err(FactoryError::FeatureOff(engine.provider)),
        InferenceProvider::Llamacpp | InferenceProvider::Vllm => {
            Err(FactoryError::NotMade(engine.provider))
        }
    }
}

/// What `$asked` is of the client a driver holds, whichever provider's it
/// is.
macro_rules! of_the_client {
    ($driver:expr, $client:ident => $asked:expr) => {
        match *$driver {
            #[cfg(feature = "anthropic")]
            InferenceDriver::Anthropic(ref $client) => $asked,
            #[cfg(feature = "google")]
            InferenceDriver::Google(ref $client) => $asked,
            #[cfg(feature = "ollama")]
            InferenceDriver::Ollama(ref $client) => $asked,
            #[cfg(feature = "openai")]
            InferenceDriver::Openai(ref $client) => $asked,
            #[cfg(feature = "together")]
            InferenceDriver::Together(ref $client) => $asked,
        }
    };
}

// A build that makes no provider's client has none to hand a generation to.
#[cfg_attr(not(feature = "requests"), allow(unused_variables))]
impl InferenceClient for InferenceDriver {
    fn provider(&self) -> InferenceProvider {
        of_the_client!(self, client => client.provider())
    }

    fn model_id(&self) -> &str {
        of_the_client!(self, client => client.model_id())
    }

    fn max_concurrency(&self) -> usize {
        of_the_client!(self, client => client.max_concurrency())
    }

    fn verify_detection_yield(&self) -> bool {
        of_the_client!(self, client => client.verify_detection_yield())
    }

    fn sends_temperature(&self) -> bool {
        of_the_client!(self, client => client.sends_temperature())
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        of_the_client!(self, client => client.limits().await)
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        of_the_client!(self, client => client.holds_to_a_schema().await)
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        of_the_client!(self, client => client.generate_text(prompt, max_tokens, temperature).await)
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        of_the_client!(self, client => {
            client
                .generate_structured(prompt, max_tokens, temperature, element_schema)
                .await
        })
    }
}
