//! What is sent of a generation, and what none is sent of.

use serde_json::{Map, Value, json};
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;
use xynolog_inference::schema::{Dialect, array_schema};
use xynolog_inference_drivers::google::GoogleInferenceClient;

use crate::api::Google;
use crate::clock::at_once;
use crate::{MODEL, driver, facts, text};

fn schema(of: Value) -> Map<String, Value> {
    of.as_object().expect("a schema").clone()
}

#[tokio::test]
async fn an_array_whose_element_google_would_not_hold_a_reply_to_is_asked_nothing_of() {
    for (element, why) in [
        // One the API ignores, and says nothing of: the reply would be held to no such thing.
        (
            schema(
                json!({"type": "object", "properties": {"kind": {"type": "string", "const": "place"}}}),
            ),
            "`const`",
        ),
        (
            schema(
                json!({"type": "object", "properties": {"kind": {"type": ["string", "null"], "enum": ["place", null]}}}),
            ),
            "`enum`",
        ),
        // One no driver knows how to send.
        (
            schema(
                json!({"type": "object", "properties": {"exact": {"type": "string", "minLength": 1}}}),
            ),
            "`minLength`",
        ),
    ] {
        let played = Google::stood_in().await;
        let asked = driver(&played);
        let failure = asked.generate_structured("p", 100, 0.0, &element).await;
        let InferenceError::ElementSchema(unsent) = failure.expect_err("no array") else {
            panic!("{why}: another failure");
        };
        let said = array_schema(&element, Dialect::AsWrittenPlainEnums).expect_err("no schema");
        assert_eq!(unsent.to_string(), said.to_string());
        assert!(unsent.to_string().contains(why), "{unsent}");
        assert!(played.asked().is_empty(), "{why}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_key_no_request_can_carry_fails_each_request_at_once_and_is_said_by_neither() {
    let played = Google::stood_in().await;
    let client = GoogleInferenceClient::new(MODEL, &played.origin, "played\nkey", &facts())
        .expect("a client is made");
    // Neither waits to be asked again.
    let failures = [
        at_once(client.limits()).await.expect_err("no limits"),
        at_once(text(&client)).await.expect_err("no text"),
    ];
    for failure in failures {
        assert!(
            matches!(failure, InferenceError::ProviderUnanswered(_)),
            "{failure:?}"
        );
        for said in [xynolog_logging::chain(&failure), format!("{failure:?}")] {
            assert!(!said.contains("played\n") && !said.contains("played\\n"));
        }
    }
    assert!(played.asked().is_empty());
}
