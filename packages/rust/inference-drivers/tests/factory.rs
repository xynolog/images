//! The client an engine names (`test_factory.py`): each provider of
//! Protocol's vocabulary, made or refused by its name, refused in a build
//! made without the feature of its name, and, where Protocol says it always
//! takes a key, refused without one by what Protocol calls it. Each refusal
//! is worded by Protocol's `factory` row.

use std::path::{Path, PathBuf};

use serde_json::Value;
use xynolog::protocol_data::{inference_provider_keys, schema};
use xynolog::service_texts::{
    worker_messages_factory_key_required, worker_messages_factory_not_made,
};
use xynolog::types::{
    Engine, InferenceProvider, InferenceProviderKeys, InferenceProviderKeysProvidersValue,
    InferenceProviderKeysProvidersValueKey,
};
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

/// Which providers take a key, and what each is called, read from
/// Protocol's checkout: the factory reads the table the SDK embeds.
fn keys() -> InferenceProviderKeys {
    inference_provider_keys(&protocol()).expect("Protocol's provider-keys table is read")
}

fn takes(
    keys: &InferenceProviderKeys,
    provider: InferenceProvider,
) -> &InferenceProviderKeysProvidersValue {
    keys.providers
        .get(provider.as_str())
        .unwrap_or_else(|| panic!("Protocol's provider-keys table has no {provider:?}"))
}

/// What the factory does with an engine of `provider` that is given a key.
/// Matched with no wildcard: a provider Protocol adds is one this decides.
fn refused(provider: InferenceProvider) -> FactoryError {
    match provider {
        InferenceProvider::Anthropic if cfg!(feature = "anthropic") => {
            FactoryError::NotMade(provider)
        }
        InferenceProvider::Anthropic => FactoryError::FeatureOff(provider),
        InferenceProvider::Ollama if cfg!(feature = "ollama") => FactoryError::NotMade(provider),
        InferenceProvider::Ollama => FactoryError::FeatureOff(provider),
        // Each comes through Protocol first, and is made once its driver is built.
        InferenceProvider::Google | InferenceProvider::Openai | InferenceProvider::Together => {
            FactoryError::NotMade(provider)
        }
        // Dropped for now.
        InferenceProvider::Llamacpp | InferenceProvider::Vllm => FactoryError::NotMade(provider),
    }
}

/// The refusal of an engine of `provider`, given `api_key`.
fn asked(provider: InferenceProvider, api_key: Option<&str>) -> FactoryError {
    let engine = Engine {
        provider,
        model: "m".to_owned(),
    };
    create_inference_client(
        &engine,
        "http://127.0.0.1:1",
        api_key,
        Some(Path::new("/no/such/catalogue.json")),
    )
    .err()
    .unwrap_or_else(|| panic!("a client was made of {provider:?}"))
}

/// Each way a key is not given, by what a failure calls it: a failure prints no key.
const UNGIVEN: [(&str, Option<&str>); 3] = [
    ("none", None),
    ("an empty one", Some("")),
    ("one of white space", Some("   ")),
];

#[test]
fn every_provider_the_protocol_names_is_refused_by_its_name_or_by_its_features() {
    let named = vocabulary();
    assert!(
        !named.is_empty(),
        "InferenceProvider's schema names no provider"
    );
    for provider in named {
        let refusal = asked(provider, Some("k"));
        assert_eq!(refusal, refused(provider), "{provider:?}");
        assert_eq!(
            refusal.to_string(),
            worker_messages_factory_not_made(provider.as_str()),
            "{provider:?}"
        );
    }
}

#[test]
fn a_provider_that_always_takes_a_key_is_refused_without_one_by_what_it_is_called() {
    let keys = keys();
    let keyed: Vec<_> = vocabulary()
        .into_iter()
        .filter(|&provider| {
            takes(&keys, provider).key == InferenceProviderKeysProvidersValueKey::Always
        })
        .collect();
    assert!(
        !keyed.is_empty(),
        "Protocol's provider-keys table says no provider always takes a key"
    );
    for provider in keyed {
        for (given, api_key) in UNGIVEN {
            let refusal = asked(provider, api_key);
            assert_eq!(
                refusal,
                FactoryError::KeyRequired(provider),
                "{provider:?} given {given}"
            );
            assert_eq!(
                refusal.to_string(),
                worker_messages_factory_key_required(&takes(&keys, provider).called),
                "{provider:?} given {given}"
            );
        }
    }
}

#[test]
fn a_provider_that_does_not_always_take_a_key_is_refused_without_one_as_with_one() {
    let keys = keys();
    let unkeyed: Vec<_> = vocabulary()
        .into_iter()
        .filter(|&provider| {
            takes(&keys, provider).key != InferenceProviderKeysProvidersValueKey::Always
        })
        .collect();
    assert!(
        !unkeyed.is_empty(),
        "Protocol's provider-keys table says every provider always takes a key"
    );
    for provider in unkeyed {
        for (given, api_key) in UNGIVEN {
            assert_eq!(
                asked(provider, api_key),
                refused(provider),
                "{provider:?} given {given}"
            );
        }
    }
}
