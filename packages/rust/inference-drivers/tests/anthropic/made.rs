//! The client the factory makes of an engine that names Anthropic
//! (`test_factory.py`), and what it says of itself (`test_interface.py`).

use std::path::Path;

use xynolog::types::{Engine, InferenceProvider};
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::factory::{InferenceDriver, create_inference_client};

use crate::api::Anthropic;

/// The client made of an engine of Anthropic's `model`, at `origin`.
fn made(model: &str, origin: &str, catalogue: Option<&Path>) -> InferenceDriver {
    let engine = Engine {
        provider: InferenceProvider::Anthropic,
        model: model.to_owned(),
    };
    create_inference_client(&engine, origin, Some("played-for-the-factory"), catalogue)
        .unwrap_or_else(|refused| panic!("no client was made: {refused}"))
}

#[tokio::test]
async fn an_anthropic_client_is_made_for_the_model_at_the_address_with_the_key() {
    let played = Anthropic::stood_in().await;
    let client = made("claude-haiku-4-5-20251001", &played.origin, None);
    assert!(matches!(client, InferenceDriver::Anthropic(_)));
    assert_eq!(client.provider(), InferenceProvider::Anthropic);
    assert_eq!(client.model_id(), "claude-haiku-4-5-20251001");
    client.limits().await.expect("the model's limits");
    assert_eq!(played.whats(), ["GET /v1/models/claude-haiku-4-5-20251001"]);
    let carried =
        played.asked()[0].header("authorization") == Some("Bearer played-for-the-factory");
    assert!(carried, "the request does not carry the key it was given");
}

#[tokio::test]
async fn a_provider_that_states_its_own_facts_never_has_the_catalogue_read() {
    // A file that is not there would fail a read.
    let played = Anthropic::stood_in().await;
    let missing = Path::new("/no/such/catalogue.json");
    let client = made("m", &played.origin, Some(missing));
    client.limits().await.expect("the model's limits");
}

#[tokio::test]
async fn a_model_is_taken_as_it_is_named() {
    let played = Anthropic::stood_in().await;
    let named = "  claude-haiku-4-5-20251001  ";
    assert_eq!(made(named, &played.origin, None).model_id(), named);
}

#[tokio::test]
async fn it_says_it_is_anthropics_asked_four_calls_at_once_and_counted() {
    let played = Anthropic::stood_in().await;
    let client = crate::driver(&played);
    assert_eq!(client.provider(), InferenceProvider::Anthropic);
    assert_eq!(client.model_id(), crate::MODEL);
    assert_eq!(client.max_concurrency(), 4);
    assert!(client.verify_detection_yield());
}
