//! What an Ollama answers a generation with, as the driver reads it: the
//! text or the array, why the model stopped and what it cost; and each way
//! there is none.

use std::error::Error;

use axum::http::StatusCode;
use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_details_not_an_object,
    worker_messages_details_not_array, worker_messages_details_not_json,
    worker_messages_errors_generation_unanswered, worker_messages_errors_refused,
    worker_messages_errors_unreadable,
};
use xynolog_inference::client::{InferenceClient, TokenUsage};
use xynolog_inference::error::{InferenceError, StructuredReadError};

use crate::played::{Answer, Ollama, generated, refused, saying};
use crate::{element, llama3};

/// The failure of a reply that could not be read.
fn unread<T: std::fmt::Debug>(answer: Result<T, InferenceError>) -> StructuredReadError {
    match answer {
        Err(InferenceError::StructuredRead(failure)) => failure,
        other => panic!("a reply that could not be read, not {other:?}"),
    }
}

/// The failure of `answer`, asked for as a text.
async fn unread_text(answer: Answer) -> StructuredReadError {
    let ollama = Ollama::scripted([answer]).await;
    unread(llama3(&ollama).generate_text("p", 100, 0.0).await)
}

/// The failure of `answer`, asked for as an array.
async fn unread_array(answer: Answer) -> StructuredReadError {
    let ollama = Ollama::scripted([answer]).await;
    let client = llama3(&ollama);
    unread(client.generate_structured("p", 100, 0.0, &element()).await)
}

#[tokio::test]
async fn the_tokens_are_answered_when_the_provider_counted_both_and_not_otherwise() {
    let counted = Some(TokenUsage {
        input_tokens: 412,
        output_tokens: 57,
    });
    for (beside, usage) in [
        (json!({"prompt_eval_count": 412, "eval_count": 57}), counted),
        // One count is no usage: what is not known is not made up.
        (json!({"prompt_eval_count": 412}), None),
        (json!({"eval_count": 57}), None),
        (json!({}), None),
    ] {
        let ollama = Ollama::scripted([generated("[]", &beside), generated("[]", &beside)]).await;
        let client = llama3(&ollama);
        let text = client.generate_text("p", 100, 0.0).await.expect("a text");
        assert_eq!((text.text.as_str(), text.usage), ("[]", usage), "{beside}");
        let array = client
            .generate_structured("p", 100, 0.0, &element())
            .await
            .expect("an array");
        assert_eq!((array.items, array.usage), (Vec::new(), usage), "{beside}");
    }
}

#[tokio::test]
async fn why_the_model_stopped_is_said_in_the_clients_words() {
    for (done_reason, stop_reason) in [
        (json!("stop"), "end_turn"),
        (json!("length"), "max_tokens"),
        (json!("load"), "load"),
        (Value::Null, "unknown"),
        (json!(""), "unknown"),
    ] {
        let beside = json!({"done_reason": done_reason});
        let ollama = Ollama::scripted([generated("text", &beside)]).await;
        let answer = llama3(&ollama).generate_text("p", 100, 0.0).await;
        assert_eq!(answer.expect("a text").stop_reason, stop_reason, "{beside}");
    }
    // None stated is none known, as a null is.
    let ollama = Ollama::scripted([saying(&json!({"response": "text"}))]).await;
    let answer = llama3(&ollama).generate_text("p", 100, 0.0).await;
    assert_eq!(answer.expect("a text").stop_reason, "unknown");
}

#[tokio::test]
async fn an_unreadable_reply_with_no_done_reason_fails_with_the_stop_reason_unknown() {
    // A shape gemma4:26b produces. `unknown` is what a worker reads to leave the failure unclassed.
    let reply = r#"entity: Cedar County ("the Society"#.repeat(200);
    let failure = unread_array(generated(&reply, &json!({"done_reason": null}))).await;
    assert_eq!(failure.stop_reason, "unknown");
    assert_eq!(
        failure.to_string(),
        worker_messages_errors_unreadable(&worker_messages_details_not_json(), "unknown")
    );
    assert!(
        failure
            .source()
            .is_some_and(|cause| cause.is::<serde_json::Error>())
    );
}

#[tokio::test]
async fn a_reply_cut_off_by_the_budget_fails_with_the_stop_reason_max_tokens() {
    let cut_off = generated(r#"[{"exact":"Par"#, &json!({"done_reason": "length"}));
    assert_eq!(unread_array(cut_off).await.stop_reason, "max_tokens");
}

#[tokio::test]
async fn an_empty_reply_is_a_failure_that_carries_the_stop_reason_on_either_path() {
    // A model that reasons out of sight can spend the whole budget before the first character of its answer.
    for (answer, stop_reason) in [
        (
            generated("", &json!({"done_reason": "length"})),
            "max_tokens",
        ),
        (generated("", &json!({"done_reason": null})), "unknown"),
        (generated("", &json!({"response": null})), "end_turn"),
        (
            saying(&json!({"done": true, "done_reason": "stop"})),
            "end_turn",
        ),
    ] {
        let words =
            worker_messages_errors_unreadable(&worker_messages_details_empty(), stop_reason);
        for failure in [
            unread_text(answer.clone()).await,
            unread_array(answer).await,
        ] {
            assert_eq!(failure.stop_reason, stop_reason);
            assert_eq!(failure.to_string(), words);
        }
    }
}

#[tokio::test]
async fn a_reply_that_is_not_a_json_array_could_not_be_read() {
    let not_json = worker_messages_details_not_json();
    for (reply, detail) in [
        (
            r#"{"entities": []}"#,
            worker_messages_details_not_array("object"),
        ),
        (r#""Paris""#, worker_messages_details_not_array("string")),
        ("12", worker_messages_details_not_array("number")),
        ("true", worker_messages_details_not_array("boolean")),
        ("null", worker_messages_details_not_array("null")),
        ("[NaN]", not_json.clone()),
        ("I found three passages.", not_json),
    ] {
        assert_eq!(
            unread_array(generated(reply, &json!({}))).await.to_string(),
            worker_messages_errors_unreadable(&detail, "end_turn"),
            "{reply}"
        );
    }
}

#[tokio::test]
async fn an_answer_that_is_not_a_json_object_could_not_be_read() {
    for answer in [
        Answer::Said(StatusCode::OK, "<html>busy</html>".to_owned()),
        saying(&json!(["hello"])),
    ] {
        let failure = unread_text(answer).await;
        assert_eq!(failure.stop_reason, "unknown");
        assert_eq!(
            failure.to_string(),
            worker_messages_errors_unreadable(&worker_messages_details_not_an_object(), "unknown")
        );
        assert!(
            failure
                .source()
                .is_some_and(|cause| cause.is::<serde_json::Error>())
        );
    }
}

#[tokio::test]
async fn a_refused_generation_is_a_status_error_that_says_what_the_provider_said_and_is_asked_once()
{
    // Any status that is no success is a refusal: a redirect is not followed. What is said of it is its
    // `error.message`, or the body as it was sent where it states none, as Ollama's own does not.
    let own = r#"{"error":"the model is loading"}"#;
    let stated = r#"{"error":{"message":"the context length is exceeded","code":400}}"#;
    for (status, body, said) in [
        (307, "error body", "error body"),
        (400, stated, "the context length is exceeded"),
        (429, own, own),
        (500, "", ""),
        (
            503,
            r#"{"error":{"message":["busy"]}}"#,
            r#"{"error":{"message":["busy"]}}"#,
        ),
    ] {
        let ollama = Ollama::scripted([refused(status, body)]).await;
        let failure = llama3(&ollama)
            .generate_text("p", 100, 0.0)
            .await
            .expect_err("a refusal");
        assert_eq!(
            failure.to_string(),
            worker_messages_errors_refused("Ollama", &status.to_string(), said)
        );
        let InferenceError::ProviderStatus(refusal) = failure else {
            panic!("{failure:?}");
        };
        assert_eq!(refusal.status, status);
        assert_eq!(ollama.generations().len(), 1);
    }
}

#[tokio::test]
async fn a_generation_whose_connection_ends_unanswered_fails_with_what_ended_it_and_is_asked_once()
{
    let ollama = Ollama::scripted([Answer::HungUp]).await;
    let failure = llama3(&ollama)
        .generate_text("p", 100, 0.0)
        .await
        .expect_err("nothing answered");
    assert!(
        matches!(failure, InferenceError::ProviderUnanswered(_)),
        "{failure:?}"
    );
    assert_eq!(
        failure.to_string(),
        worker_messages_errors_generation_unanswered("llama3", "Ollama")
    );
    let cause = failure.source().expect("what ended it");
    assert!(cause.is::<reqwest::Error>(), "{cause:?}");
    assert!(!failure.to_string().contains(&cause.to_string()));
    assert_eq!(ollama.generations().len(), 1);
}
