//! The model's window, as it is found in a list that holds more than it.

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_errors_limits_unstated, worker_messages_said_limits_from_together,
};
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;

use crate::api::{LISTED, Together, listed};
use crate::driver;
use crate::stand_in::saying;

/// The window learned of a list of these `models`.
async fn window(models: Value) -> Result<u64, InferenceError> {
    let played = Together::stood_in().await;
    played.set_model(saying(200, &models));
    let learned = driver(&played).limits().await?;
    Ok(learned.wire.context_tokens)
}

#[tokio::test]
async fn the_models_entry_is_found_among_whatever_else_the_list_holds() {
    let models = json!([
        "no entry",
        null,
        {"id": 7, "context_length": 1},
        {"context_length": 2},
        listed(&LISTED.to_uppercase(), json!(3)),
        listed(&format!("{LISTED}-longer"), json!(4)),
        listed(LISTED, json!(8192)),
    ]);
    assert_eq!(window(models).await.expect("a window"), 8192);
}

#[tokio::test]
async fn a_window_that_is_no_number_of_tokens_is_the_catalogues() {
    for stated in [json!("8192"), json!(-1), json!(true), json!([8192])] {
        let learned = window(json!([listed(LISTED, stated.clone())])).await;
        assert_eq!(learned.expect("a window"), 262_144, "{stated}");
    }
    // One the entry leaves out, as null is.
    let learned = window(json!([{"id": LISTED}])).await;
    assert_eq!(learned.expect("a window"), 262_144);
}

#[tokio::test]
async fn a_list_of_nothing_has_no_such_model() {
    match window(json!([])).await {
        Err(InferenceError::LimitsUnstated(unstated)) => assert_eq!(
            unstated.to_string(),
            worker_messages_errors_limits_unstated(
                LISTED,
                &worker_messages_said_limits_from_together()
            )
        ),
        other => panic!("{other:?}"),
    }
}
