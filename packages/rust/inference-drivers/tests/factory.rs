//! The client an engine names (`test_factory.py`): each provider of
//! Protocol's vocabulary, made or refused by its name, and refused by its
//! feature's name in a build made without it.

use std::path::{Path, PathBuf};

use serde_json::Value;
use xynolog::protocol_data::schema;
use xynolog::types::{Engine, InferenceProvider};
use xynolog_inference_drivers::factory::{FactoryError, create_inference_client};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// Every provider Protocol's `InferenceProvider` names, read from its
/// schema.
fn vocabulary() -> Vec<InferenceProvider> {
    let stated = schema(
        &protocol(),
        "https://xynolog.org/protocol/InferenceProvider.json",
    )
    .expect("InferenceProvider's schema is read");
    let Some(Value::Array(named)) = stated.get("enum") else {
        panic!("InferenceProvider's schema names its providers as an enum: {stated}");
    };
    named
        .iter()
        .map(|provider| {
            serde_json::from_value(provider.clone())
                .unwrap_or_else(|unread| panic!("{provider} is no InferenceProvider: {unread}"))
        })
        .collect()
}

/// What the factory does with an engine of `provider`. Matched with no
/// wildcard: a provider Protocol adds is one this decides.
fn refused(provider: InferenceProvider) -> FactoryError {
    match provider {
        InferenceProvider::Anthropic if cfg!(feature = "anthropic") => {
            FactoryError::NotMade(provider)
        }
        InferenceProvider::Anthropic => FactoryError::FeatureOff("anthropic"),
        InferenceProvider::Ollama if cfg!(feature = "ollama") => FactoryError::NotMade(provider),
        InferenceProvider::Ollama => FactoryError::FeatureOff("ollama"),
        // Each comes through Protocol first, and is made once its driver is built.
        InferenceProvider::Google | InferenceProvider::Openai | InferenceProvider::Together => {
            FactoryError::NotMade(provider)
        }
        // Dropped for now.
        InferenceProvider::Llamacpp | InferenceProvider::Vllm => FactoryError::NotMade(provider),
    }
}

#[test]
fn every_provider_the_protocol_names_is_refused_by_its_name_or_by_its_features() {
    let named = vocabulary();
    assert!(
        !named.is_empty(),
        "InferenceProvider's schema names no provider"
    );
    for provider in named {
        let engine = Engine {
            provider,
            model: "m".to_owned(),
        };
        let refusal = create_inference_client(
            &engine,
            "http://127.0.0.1:1",
            Some("k"),
            Some(Path::new("/no/such/catalogue.json")),
        )
        .err()
        .unwrap_or_else(|| panic!("a client was made of {provider:?}"));
        assert_eq!(refusal, refused(provider), "{provider:?}");
    }
}
