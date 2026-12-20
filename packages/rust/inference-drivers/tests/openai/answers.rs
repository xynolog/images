//! What is made of answers Protocol's table has none of.

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_details_several,
    worker_messages_errors_generation_failed, worker_messages_errors_unreadable,
    worker_messages_errors_withheld, worker_messages_stop_details_explanation,
};
use xynolog_inference::client::TokenUsage;
use xynolog_inference::error::InferenceError;

use crate::api::{
    OpenAi, Reply, counted, failed, message, message_of, output_text, reasoning, refusal, replied,
    reply,
};
use crate::{driver, structured, text};

/// An answer's text that is an array of nothing.
const NO_ELEMENT: &str = r#"{"elements":[]}"#;

/// How a text and an array answered with `reply` each fail. Neither is asked
/// for again: the provider answered.
async fn failures(reply: Reply) -> [InferenceError; 2] {
    let played = OpenAi::stood_in().await;
    played.script([reply.clone(), reply]);
    let client = driver(&played);
    let failures = [
        text(&client).await.expect_err("no text"),
        structured(&client).await.expect_err("no array"),
    ];
    assert_eq!(played.generations().len(), 2);
    failures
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

/// Holds that `reply`, which stopped for `stop_reason`, is unread for
/// `detail`.
async fn is_unread(reply: Reply, detail: &str, stop_reason: &str) {
    for failure in failures(reply).await {
        assert_eq!(
            failure.to_string(),
            worker_messages_errors_unreadable(detail, stop_reason)
        );
        assert!(
            matches!(&failure, InferenceError::StructuredRead(unread) if unread.stop_reason == stop_reason),
            "{failure:?}"
        );
    }
}

#[tokio::test]
async fn a_refusal_is_withheld_whatever_is_beside_it_and_whether_or_not_it_says_why() {
    let why = worker_messages_stop_details_explanation("I cannot.");
    let refused = refusal("I cannot.");
    let beside = message(&[output_text(NO_ELEMENT), refused.clone()]);
    is_withheld(replied(vec![beside]), "refusal", &why).await;
    let after = vec![message(&[output_text(NO_ELEMENT)]), message(&[refused])];
    is_withheld(replied(after), "refusal", &why).await;
    is_withheld(replied(vec![message(&[refusal("")])]), "refusal", "").await;
}

#[tokio::test]
async fn a_generation_that_failed_is_withheld_only_for_a_code_that_says_it_was_blocked() {
    is_withheld(failed(json!({"code": "bio_policy"})), "bio_policy", "").await;

    let why = worker_messages_stop_details_explanation("It broke.");
    for (error, code, why) in [
        // Of what was sent, and none of it what the provider will not answer.
        (
            json!({"code": "invalid_image", "message": "It broke."}),
            "invalid_image",
            &*why,
        ),
        (
            json!({"code": "a_code_of_tomorrow", "message": "It broke."}),
            "a_code_of_tomorrow",
            &why,
        ),
        (json!({"code": "server_error"}), "server_error", ""),
        (json!({"code": "", "message": ""}), "unknown", ""),
    ] {
        // Whatever it had written is not an answer.
        let broken = Reply {
            output: reply(NO_ELEMENT).output,
            ..failed(error)
        };
        for failure in failures(broken).await {
            assert!(
                matches!(failure, InferenceError::ProviderFailed(_)),
                "{code}: {failure:?}"
            );
            assert_eq!(
                failure.to_string(),
                worker_messages_errors_generation_failed("OpenAI", code, why)
            );
        }
    }
}

#[tokio::test]
async fn two_final_texts_are_none_whether_in_one_message_or_in_two() {
    let two = worker_messages_details_several("2");
    let one = || output_text(NO_ELEMENT);
    is_unread(replied(vec![message(&[one(), one()])]), &two, "end_turn").await;
    let apart = vec![message(&[one()]), message_of("final_answer", NO_ELEMENT)];
    is_unread(replied(apart), &two, "end_turn").await;
}

#[tokio::test]
async fn an_answer_with_no_final_text_is_empty_whatever_else_is_in_it() {
    let empty = worker_messages_details_empty();
    for output in [
        Vec::new(),
        vec![message(&[])],
        vec![message(&[output_text("")])],
        vec![reasoning(), message_of("commentary", "I will look first.")],
        vec![json!({"type": "message", "content": null})],
        vec![json!("no item")],
    ] {
        is_unread(replied(output).cut_off(), &empty, "max_tokens").await;
    }
}

#[tokio::test]
async fn an_array_is_read_of_the_final_answer_alone() {
    let played = OpenAi::stood_in().await;
    played.script([replied(vec![
        reasoning(),
        message_of("commentary", "I will look first."),
        message_of("final_answer", r#"{"elements":[{"exact":"Paris"}]}"#),
    ])]);
    let array = structured(&driver(&played)).await.expect("an array");
    assert_eq!(array.items, [json!({"exact": "Paris"})]);
}

#[tokio::test]
async fn a_status_that_is_no_end_is_why_the_model_stopped_in_the_providers_word() {
    for (status, incomplete, stop_reason) in [
        (Some("cancelled"), None, "cancelled"),
        (Some("in_progress"), None, "in_progress"),
        (Some("queued"), None, "queued"),
        // The reason an incomplete answer states is one of that status alone.
        (Some("completed"), Some("content_filter"), "end_turn"),
        (Some(""), None, "unknown"),
        (None, None, "unknown"),
    ] {
        let played = OpenAi::stood_in().await;
        let ended = reply(NO_ELEMENT).ended(status, incomplete);
        played.script([ended.clone(), ended]);
        let client = driver(&played);
        assert_eq!(
            text(&client).await.expect("a text").stop_reason,
            stop_reason
        );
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
        (json!({"input_tokens": 412}), None),
        (json!({"output_tokens": 97}), None),
        (json!({"input_tokens": "412", "output_tokens": true}), None),
        (Value::Null, None),
    ] {
        let played = OpenAi::stood_in().await;
        let answer = reply(NO_ELEMENT).counted(usage.clone());
        played.script([answer.clone(), answer]);
        let client = driver(&played);
        let tokens = tokens.map(|(input_tokens, output_tokens)| TokenUsage {
            input_tokens,
            output_tokens,
        });
        assert_eq!(
            text(&client).await.expect("a text").usage,
            tokens,
            "{usage}"
        );
        let array = structured(&client).await.expect("an array");
        assert_eq!(array.usage, tokens, "{usage}");
    }
}
