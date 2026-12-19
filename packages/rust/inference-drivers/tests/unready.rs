//! An engine asked for in a process that can make no client to send its
//! requests with: it is refused, with the cause, and nothing panics. A
//! service can then refuse to start in words.
//!
//! What a process can make is the whole process's, so nothing else is tested
//! here: no test of this program installs a crypto provider, but for the one
//! that runs alone.

#![cfg(any(feature = "ollama", feature = "anthropic"))]

use std::error::Error;
use std::path::Path;

use xynolog::protocol_data::inference_provider_keys;
use xynolog::types::{Engine, InferenceProvider};
use xynolog_inference_drivers::factory::{FactoryError, create_inference_client};

/// Every provider this build makes a client of.
const MADE: &[InferenceProvider] = &[
    #[cfg(feature = "anthropic")]
    InferenceProvider::Anthropic,
    #[cfg(feature = "ollama")]
    InferenceProvider::Ollama,
];

/// Holds that an engine of `provider` is refused as one no client can be
/// made for, by what Protocol calls the provider, and answers the cause.
fn refused(provider: InferenceProvider) -> String {
    let engine = Engine {
        provider,
        model: "m".to_owned(),
    };
    let refusal = create_inference_client(&engine, "http://127.0.0.1:1", Some("k"), None)
        .err()
        .expect("no client is made");
    assert!(
        matches!(refusal, FactoryError::Unready { provider: refused, .. } if refused == provider),
        "{refusal:?}"
    );
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let keys = inference_provider_keys(&protocol).expect("Protocol's provider-keys table is read");
    let said = refusal.to_string();
    assert!(
        said.contains(&keys.providers[provider.as_str()].called),
        "{said}"
    );
    let cause = refusal.source().expect("what it was refused for");
    let cause = xynolog_logging::chain(cause);
    assert!(
        !cause.is_empty() && !said.contains(&cause),
        "{said}: {cause}"
    );
    cause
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
            let cause = refused(provider);
            assert!(cause.contains("certificates"), "{provider:?}: {cause}");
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
