//! What Protocol's provider-keys table says of each provider: whether it
//! takes a key, and what it is called.

use std::sync::LazyLock;

use xynolog::service_tables;
use xynolog::types::{
    InferenceProvider, InferenceProviderKeys, InferenceProviderKeysProvidersValue,
};

/// The row of `provider`.
pub(crate) fn keys(provider: InferenceProvider) -> &'static InferenceProviderKeysProvidersValue {
    static KEYS: LazyLock<InferenceProviderKeys> = LazyLock::new(|| {
        service_tables::inference_provider_keys()
            .expect("the SDK embeds Protocol's provider-keys table, which reads as its type")
    });
    KEYS.providers.get(&provider).unwrap_or_else(|| {
        panic!(
            "Protocol's provider-keys table names every provider, and not {}",
            provider.as_str()
        )
    })
}
