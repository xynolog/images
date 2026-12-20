//! What is sent of a generation, and what none is sent of.

use serde_json::json;
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;
use xynolog_inference::schema::{Dialect, array_schema};
use xynolog_inference_drivers::openai::OpenAiInferenceClient;

use crate::api::{OpenAi, reply};
use crate::clock::at_once;
use crate::{MODEL, PLAYED_KEY, driver, facts, keyed, text};

#[tokio::test]
async fn an_array_whose_element_cannot_be_sent_is_asked_nothing_of() {
    let played = OpenAi::stood_in().await;
    let element =
        json!({"type": "object", "properties": {"exact": {"type": "string", "minLength": 1}}});
    let element = element.as_object().expect("a schema");
    let client = driver(&played);
    let failure = client.generate_structured("p", 100, 0.0, element).await;
    let InferenceError::ElementSchema(unsent) = failure.expect_err("no array") else {
        panic!("another failure");
    };
    let said = array_schema(element, Dialect::ObjectRootAllRequired).expect_err("no schema");
    assert_eq!(unsent.to_string(), said.to_string());
    assert!(played.asked().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_key_no_request_can_carry_fails_a_generation_at_once_and_is_not_said() {
    let played = OpenAi::stood_in().await;
    // It does not wait to be asked again.
    let failure = at_once(text(&keyed(&played, "played\nkey"))).await;
    let failure = failure.expect_err("no text");
    assert!(
        matches!(failure, InferenceError::ProviderUnanswered(_)),
        "{failure:?}"
    );
    for said in [xynolog_logging::chain(&failure), format!("{failure:?}")] {
        assert!(!said.contains("played\n") && !said.contains("played\\n"));
    }
    assert!(played.asked().is_empty());
}

#[tokio::test]
async fn the_address_of_an_engine_may_end_in_a_slash() {
    let played = OpenAi::stood_in().await;
    played.script([reply("ok")]);
    let address = format!("{}/", played.origin);
    let client = OpenAiInferenceClient::new(MODEL, &address, PLAYED_KEY, &facts());
    text(&client.expect("a client is made"))
        .await
        .expect("a text");
    assert_eq!(played.whats(), ["POST /responses"]);
}
