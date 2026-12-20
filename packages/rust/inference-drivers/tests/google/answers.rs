//! What is made of answers Protocol's table has none of.

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_errors_unreadable,
    worker_messages_errors_withheld, worker_messages_stop_details_prompt_blocked,
};
use xynolog_inference::client::TokenUsage;
use xynolog_inference::error::InferenceError;

use crate::api::{Google, Reply, blocked, reply};
use crate::{driver, structured, text};

/// How a text and an array answered with `reply` each fail.
async fn failures(reply: Reply) -> [InferenceError; 2] {
    let played = Google::stood_in().await;
    played.script([reply.clone(), reply]);
    let client = driver(&played);
    [
        text(&client).await.expect_err("no text"),
        structured(&client).await.expect_err("no array"),
    ]
}

/// Holds that `reply` is an answer withheld for `reason`, which `why` says
/// more of.
async fn is_withheld(reply: Reply, reason: &str, why: &str) {
    for failure in failures(reply).await {
        let InferenceError::ProviderWithheld(withheld) = &failure else {
            panic!("{reason}: {failure:?}");
        };
        assert_eq!(withheld.reason, reason);
        assert_eq!(
            failure.to_string(),
            worker_messages_errors_withheld(reason, why)
        );
    }
}

/// Holds that `reply`, which stopped for `stop_reason`, has nothing in it.
async fn is_empty(reply: Reply, stop_reason: &str) {
    for failure in failures(reply).await {
        let words =
            worker_messages_errors_unreadable(&worker_messages_details_empty(), stop_reason);
        assert_eq!(failure.to_string(), words);
        assert!(
            matches!(&failure, InferenceError::StructuredRead(unread) if unread.stop_reason == stop_reason),
            "{failure:?}"
        );
    }
}

#[tokio::test]
async fn a_blocked_prompt_is_withheld_for_whatever_reason_and_beside_whatever_candidate() {
    let why = worker_messages_stop_details_prompt_blocked();
    is_withheld(
        blocked("A_REASON_OF_TOMORROW"),
        "A_REASON_OF_TOMORROW",
        &why,
    )
    .await;
    for candidate in [reply("[]"), reply("[]").stopped("RECITATION")] {
        let beside = Reply {
            prompt_feedback: Some(json!({"blockReason": "SAFETY"})),
            ..candidate
        };
        is_withheld(beside, "SAFETY", &why).await;
    }
}

#[tokio::test]
async fn an_answer_withheld_with_no_word_of_why_says_the_reason_alone() {
    is_withheld(reply("[]").stopped("SAFETY"), "SAFETY", "").await;
    let nothing_said = reply("[]")
        .stopped("SAFETY")
        .with("finishMessage", json!(""));
    is_withheld(nothing_said, "SAFETY", "").await;
    let nothing_written = reply("").stopped("SPII").with("content", Value::Null);
    is_withheld(nothing_written, "SPII", "").await;
}

#[tokio::test]
async fn what_is_said_of_a_prompt_that_was_not_blocked_withholds_nothing() {
    let played = Google::stood_in().await;
    let rated =
        json!({"safetyRatings": [{"category": "HARM_CATEGORY_HARASSMENT", "probability": "LOW"}]});
    played.script([Reply {
        prompt_feedback: Some(rated),
        ..reply("ok")
    }]);
    assert_eq!(text(&driver(&played)).await.expect("a text").text, "ok");
}

#[tokio::test]
async fn an_answer_with_no_text_is_empty_whatever_else_is_in_it() {
    let cut_off = || reply("").stopped("MAX_TOKENS");
    is_empty(cut_off(), "max_tokens").await;
    is_empty(cut_off().with("content", Value::Null), "max_tokens").await;
    is_empty(
        cut_off().with("content", json!({"role": "model"})),
        "max_tokens",
    )
    .await;
    let image = json!([{"inlineData": {"mimeType": "image/png", "data": "AAAA"}}]);
    is_empty(cut_off().in_parts(image), "max_tokens").await;
    for candidates in [None, Some(Vec::new())] {
        let none = Reply {
            candidates,
            usage: None,
            prompt_feedback: None,
        };
        is_empty(none, "unknown").await;
    }
}

#[tokio::test]
async fn the_tokens_are_the_ones_the_provider_counted_and_none_where_it_did_not_count_both() {
    let both = |input_tokens, output_tokens| {
        Some(TokenUsage {
            input_tokens,
            output_tokens,
        })
    };
    for (counted, usage) in [
        (
            json!({"promptTokenCount": 412, "candidatesTokenCount": 57, "thoughtsTokenCount": 40}),
            both(412, 97),
        ),
        (
            json!({"promptTokenCount": 412, "candidatesTokenCount": 57}),
            both(412, 57),
        ),
        (
            json!({"promptTokenCount": 412, "thoughtsTokenCount": 40}),
            both(412, 40),
        ),
        (
            json!({"promptTokenCount": 412, "candidatesTokenCount": 0}),
            both(412, 0),
        ),
        // Not known is not nothing.
        (json!({"promptTokenCount": 412}), None),
        (json!({"candidatesTokenCount": 57}), None),
        (
            json!({"promptTokenCount": "412", "candidatesTokenCount": true}),
            None,
        ),
        (json!({}), None),
    ] {
        let played = Google::stood_in().await;
        played.script([reply("[]").counted(counted.clone())]);
        played.script([reply("[]").counted(counted.clone())]);
        let client = driver(&played);
        assert_eq!(text(&client).await.expect("text").usage, usage, "{counted}");
        let array = structured(&client).await.expect("an array");
        assert_eq!(array.usage, usage, "{counted}");
    }
}
