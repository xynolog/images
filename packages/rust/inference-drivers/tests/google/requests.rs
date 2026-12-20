//! What no generation is sent of.

use serde_json::{Map, Value, json};
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;
use xynolog_inference::schema::{Dialect, array_schema};

use crate::api::Google;
use crate::driver;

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
