//! An engine asked for in a process that can make no client to send its
//! requests with: it is refused, with the cause, and nothing panics. A
//! service can then refuse to start in words.
//!
//! What a process can make is the whole process's, so nothing else is tested
//! here: no test of this program installs a crypto provider, but for the one
//! that runs alone.

#![cfg(feature = "requests")]

#[path = "support/catalogue.rs"]
mod catalogue;

use std::error::Error;
use std::path::Path;

use xynolog::protocol_data::inference_provider_keys;
use xynolog::service_texts::worker_messages_factory_unready;
use xynolog::types::{Engine, InferenceProvider};
use xynolog_inference_drivers::factory::{FactoryError, create_inference_client};

/// Every provider this build makes a client of.
const MADE: &[InferenceProvider] = &[
    #[cfg(feature = "anthropic")]
    InferenceProvider::Anthropic,
    #[cfg(feature = "google")]
    InferenceProvider::Google,
    #[cfg(feature = "ollama")]
    InferenceProvider::Ollama,
    #[cfg(feature = "openai")]
    InferenceProvider::Openai,
    #[cfg(feature = "together")]
    InferenceProvider::Together,
];

/// Holds that an engine of `provider` is refused as one no client can be
/// made for, in Protocol's words, and answers why.
fn refused(provider: InferenceProvider) -> String {
    let engine = Engine {
        provider,
        model: catalogue::listed(provider),
    };
    let refusal = create_inference_client(
        &engine,
        "http://127.0.0.1:1",
        Some("k"),
        &catalogue::catalogue(),
    )
    .err()
    .expect("no client is made");
    // A log line that follows the causes says each once: why is in the words, and nothing is beneath them.
    assert!(refusal.source().is_none(), "{refusal:?}");
    let said = refusal.to_string();
    let FactoryError::Unready {
        provider: refused,
        why,
    } = refusal
    else {
        panic!("{refusal:?}");
    };
    assert_eq!(refused, provider);
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let keys = inference_provider_keys(&protocol).expect("Protocol's provider-keys table is read");
    assert_eq!(
        said,
        worker_messages_factory_unready(&keys.providers[&provider].called, &why)
    );
    assert!(!why.is_empty());
    why
}

#[test]
fn a_process_that_installed_no_crypto_provider_is_refused_a_client() {
    for &provider in MADE {
        refused(provider);
    }
}

/// On Linux, whose certificates are files: the ones this variable names,
/// where it is set, as rustls-native-certs reads it.
#[cfg(target_os = "linux")]
#[test]
fn a_machine_with_no_certificates_to_trust_is_refused_a_client() {
    const CERTIFICATES: &str = "SSL_CERT_FILE";
    const NONE: &str = "/dev/null";
    if std::env::var(CERTIFICATES).is_ok_and(|file| file == NONE) {
        let _ = rustls::crypto::ring::default_provider().install_default();
        for &provider in MADE {
            let why = refused(provider);
            assert!(why.contains("certificates"), "{provider:?}: {why}");
        }
        return;
    }
    let ran = std::process::Command::new(std::env::current_exe().expect("this program"))
        .args([
            "a_machine_with_no_certificates_to_trust_is_refused_a_client",
            "--exact",
        ])
        .env(CERTIFICATES, NONE)
        .env_remove("SSL_CERT_DIR")
        .output()
        .expect("this program runs");
    let wrote = String::from_utf8_lossy(&ran.stdout);
    assert!(
        ran.status.success() && wrote.contains("1 passed"),
        "{wrote}"
    );
}
