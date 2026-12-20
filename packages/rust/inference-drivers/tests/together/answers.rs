//! What is made of answers Protocol's table has none of.

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_details_several,
    worker_messages_errors_unreadable,
};
use xynolog_inference::client::TokenUsage;
use xynolog_inference::error::InferenceError;

use crate::api::{Reply, Together, choice, counted, replied, reply};
use crate::{driver, structured, text};

/// Holds that `reply`, which stopped for `stop_reason`, is unread for
/// `detail`, as a text and as an array. Neither is asked for again: the
/// provider answered.
async fn is_unread(reply: Reply, detail: &str, stop_reason: &str) {
    let played = Together::stood_in().await;
    played.script([reply.clone(), reply]);
    let client = driver(&played);
    for failure in [
        text(&client).await.expect_err("no text"),
        structured(&client).await.expect_err("no array"),
    ] {
        assert_eq!(
            failure.to_string(),
            worker_messages_errors_unreadable(detail, stop_reason)
        );
        assert!(
            matches!(&failure, InferenceError::StructuredRead(unread) if unread.stop_reason == stop_reason),
            "{failure:?}"
        );
    }
    assert_eq!(played.generations().len(), 2);
}

#[tokio::test]
async fn an_answer_with_no_text_is_empty_whatever_else_is_in_it() {
    let empty = worker_messages_details_empty();
    for content in [Value::Null, json!(""), json!(["[]"]), json!({"text": "[]"})] {
        let cut_off = reply("").stopped(json!("length")).with("content", content);
        is_unread(cut_off, &empty, "max_tokens").await;
    }
    // What it thought is no answer, though an array is all it thought.
    for named in ["reasoning", "reasoning_content"] {
        let thought = reply("").with(named, json!("[]"));
        is_unread(thought, &empty, "end_turn").await;
    }
    for choices in [json!([]), Value::Null, json!("no choices"), json!([null])] {
        is_unread(replied(choices), &empty, "unknown").await;
    }
}

#[tokio::test]
async fn of_several_answers_the_first_says_why_the_model_stopped_and_none_is_read() {
    let several = worker_messages_details_several("3");
    let three = replied(json!([choice("[]"), choice("[]"), choice("[]")]));
    is_unread(three.stopped(json!("length")), &several, "max_tokens").await;
}

#[tokio::test]
async fn why_the_model_stopped_is_the_providers_word_where_it_is_neither_an_end_nor_a_cut() {
    for (reason, stop_reason) in [
        (json!("function_call"), "function_call"),
        (json!("a_reason_of_tomorrow"), "a_reason_of_tomorrow"),
        (json!("STOP"), "STOP"),
        (json!(""), "unknown"),
        (json!(7), "unknown"),
    ] {
        let played = Together::stood_in().await;
        let ended = reply("[]").stopped(reason);
        played.script([ended.clone(), ended]);
        let client = driver(&played);
        let answer = text(&client).await.expect("a text");
        assert_eq!(answer.stop_reason, stop_reason);
        let array = structured(&client).await.expect("an array");
        assert_eq!(array.stop_reason, stop_reason);
    }
}

#[tokio::test]
async fn the_tokens_are_the_ones_the_provider_counted_and_none_where_it_did_not_count_both() {
    for (usage, tokens) in [
        (counted(412, 97), Some((412, 97))),
        (counted(412, 0), Some((412, 0))),
        // Not known is not nothing.
        (json!({"prompt_tokens": 412}), None),
        (json!({"completion_tokens": 97}), None),
        (
            json!({"prompt_tokens": "412", "completion_tokens": true}),
            None,
        ),
        (Value::Null, None),
    ] {
        let played = Together::stood_in().await;
        let answer = reply("[]").counted(usage.clone());
        played.script([answer.clone(), answer]);
        let client = driver(&played);
        let tokens = tokens.map(|(input_tokens, output_tokens)| TokenUsage {
            input_tokens,
            output_tokens,
        });
        let answer = text(&client).await.expect("a text");
        assert_eq!(answer.usage, tokens, "{usage}");
        let array = structured(&client).await.expect("an array");
        assert_eq!(array.usage, tokens, "{usage}");
    }
}
