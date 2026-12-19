//! The client the factory makes of an engine that names Ollama
//! (`test_factory.py`), and what it says of itself (`test_interface.py`).

use std::path::Path;

use serde_json::json;
use xynolog::types::{Engine, InferenceProvider};
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::factory::{InferenceDriver, create_inference_client};

use crate::played::{Ollama, window};

fn made(model: &str, base_url: &str, api_key: Option<&str>) -> InferenceDriver {
    // What a binary that links the driver installs as it starts.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let engine = Engine {
        provider: InferenceProvider::Ollama,
        model: model.to_owned(),
    };
    // An Ollama states its own facts: a catalogue that is not there is never read.
    let catalogue = Some(Path::new("/no/such/catalogue.json"));
    create_inference_client(&engine, base_url, api_key, catalogue)
        .unwrap_or_else(|refusal| panic!("no client was made: {refusal}"))
}

#[tokio::test]
async fn an_ollama_client_is_made_for_the_model_at_the_address_and_sends_no_key() {
    for api_key in [None, Some("k")] {
        let ollama = Ollama::showing(window(8192)).await;
        let client = made("llama3.2", &ollama.origin, api_key);
        assert_eq!(client.provider(), InferenceProvider::Ollama);
        assert_eq!(client.model_id(), "llama3.2");
        client.limits().await.expect("its limits");
        assert_eq!(ollama.shows(), [json!({"model": "llama3.2"})]);
        assert!(!ollama.asked()[0].headers.contains_key("authorization"));
    }
}

#[test]
fn it_says_it_is_ollamas_asked_one_call_at_a_time_and_its_detections_are_verified() {
    // One local model has no room for calls at once, as a hosted one does. Every real provider's detections are
    // verified against a count.
    let client = made("llama3", "http://127.0.0.1:1", None);
    assert_eq!(client.provider(), InferenceProvider::Ollama);
    assert_eq!(client.model_id(), "llama3");
    assert_eq!(client.max_concurrency(), 1);
    assert!(client.verify_detection_yield());
}
