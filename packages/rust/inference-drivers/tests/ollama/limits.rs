//! A model's limits: learned from `/api/show`, once for every caller, kept,
//! and refused where they cannot be learned (M2, M3).

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_errors_limits_refused, worker_messages_errors_limits_unanswered,
    worker_messages_errors_limits_unstated, worker_messages_said_limits_from_ollama,
};
use xynolog::types::InferenceLimits;
use xynolog_inference::client::{InferenceClient, Limits};
use xynolog_inference::error::InferenceError;

use crate::played::{Answer, Ollama, SHOW, refused, saying, shown, window};
use crate::{llama3, pass, settle, soon};

/// One window for what goes in and what comes out, as an Ollama model's is.
fn shared(context_tokens: u64) -> Limits {
    Limits {
        wire: InferenceLimits {
            context_tokens,
            max_output_tokens: context_tokens,
            accepts_temperature: Some(true),
        },
        output_tokens_per_hour: None,
    }
}

/// The limits the driver learns of a model whose metadata is `model_info`.
async fn learned(model_info: Value) -> Limits {
    let ollama = Ollama::showing(shown(&model_info)).await;
    llama3(&ollama).limits().await.expect("its limits")
}

#[tokio::test]
async fn it_learns_the_models_window_from_api_show_once_and_keeps_it() {
    let ollama = Ollama::showing(window(8192)).await;
    let client = llama3(&ollama);
    assert_eq!(client.limits().await.expect("its limits"), shared(8192));
    assert_eq!(client.limits().await.expect("its limits"), shared(8192));
    assert_eq!(ollama.shows(), [json!({"model": "llama3"})]);
    assert_eq!(
        ollama.asked()[0].headers["content-type"],
        "application/json"
    );
}

#[tokio::test]
async fn it_holds_a_reply_to_a_schema_whatever_the_model_and_asks_nothing_to_say_so() {
    let ollama = Ollama::showing(refused(404, "model 'llama3' not found")).await;
    let client = llama3(&ollama);
    client.holds_to_a_schema().await.expect("it holds one");
    assert!(ollama.asked().is_empty());
}

#[tokio::test]
async fn it_takes_any_context_length_when_the_model_names_no_architecture() {
    let model_info = json!({"qwen2.context_length": 32768});
    assert_eq!(learned(model_info).await, shared(32768));
}

#[tokio::test]
async fn the_architectures_own_context_length_is_taken_before_any_other() {
    let model_info = json!({
        "other.context_length": 111,
        "general.architecture": "llama",
        "llama.context_length": 4096,
    });
    assert_eq!(learned(model_info).await, shared(4096));
}

#[tokio::test]
async fn a_context_length_is_any_member_that_states_one_wherever_it_stands_among_those_that_do_not()
{
    for model_info in [
        json!({"a.context_length": 0, "b.context_length": 4096}),
        json!({"a.context_length": 4096, "b.context_length": 0}),
        json!({"general.architecture": "a", "a.context_length": null, "b.context_length": 4096}),
        json!({"general.architecture": "b", "a.context_length": 4096}),
    ] {
        assert_eq!(
            learned(model_info.clone()).await,
            shared(4096),
            "{model_info}"
        );
    }
}

#[tokio::test]
async fn limits_the_provider_refuses_to_state_are_a_status_error_that_says_what_it_said_and_are_not_kept()
 {
    let said = r#"{"error":"the model is loading"}"#;
    let ollama = Ollama::showing(refused(500, said)).await;
    let client = llama3(&ollama);
    let failure = client.limits().await.expect_err("its limits are refused");
    assert_eq!(
        failure.to_string(),
        worker_messages_errors_limits_refused(
            "llama3",
            &worker_messages_said_limits_from_ollama(),
            "500",
            said
        )
    );
    let InferenceError::ProviderStatus(refusal) = failure else {
        panic!("{failure:?}");
    };
    assert_eq!(refusal.status, 500);

    ollama.show(refused(404, r#"{"error":{"message":"no such model"}}"#));
    assert_eq!(
        client.limits().await.expect_err("refused").to_string(),
        worker_messages_errors_limits_refused(
            "llama3",
            &worker_messages_said_limits_from_ollama(),
            "404",
            "no such model"
        )
    );

    // The provider recovers, and the next call asks again.
    ollama.show(window(8192));
    assert_eq!(client.limits().await.expect("its limits"), shared(8192));
    assert_eq!(ollama.shows().len(), 3);
}

#[tokio::test]
async fn a_show_that_states_no_context_length_is_refused() {
    let not_json = Answer::Said(axum::http::StatusCode::OK, "not JSON".to_owned());
    for (said, answer) in [
        ("none", shown(&json!({"general.architecture": "llama"}))),
        ("zero", window(0)),
        (
            "text",
            shown(&json!({"general.architecture": "llama", "llama.context_length": "8192"})),
        ),
        ("no model_info", saying(&json!({}))),
        ("a model_info that is no object", shown(&json!([8192]))),
        ("not an object", saying(&json!([8192]))),
        ("not JSON", not_json),
    ] {
        let ollama = Ollama::showing(answer).await;
        let failure = llama3(&ollama).limits().await.expect_err(said);
        assert!(
            matches!(failure, InferenceError::LimitsUnstated(_)),
            "{said}: {failure:?}"
        );
        assert_eq!(
            failure.to_string(),
            worker_messages_errors_limits_unstated(
                "llama3",
                &worker_messages_said_limits_from_ollama()
            ),
            "{said}"
        );
    }
}

#[tokio::test]
async fn limits_whose_request_ends_unanswered_fail_with_what_ended_it_and_are_not_kept() {
    let ollama = Ollama::showing(Answer::HungUp).await;
    let client = llama3(&ollama);
    let failure = client.limits().await.expect_err("nothing answered");
    assert!(
        matches!(failure, InferenceError::ProviderUnanswered(_)),
        "{failure:?}"
    );
    assert_eq!(
        failure.to_string(),
        worker_messages_errors_limits_unanswered(
            "llama3",
            &worker_messages_said_limits_from_ollama()
        )
    );
    let cause = failure.source().expect("what ended it");
    assert!(cause.is::<reqwest::Error>(), "{cause:?}");
    assert!(!failure.to_string().contains(&cause.to_string()));
    assert_eq!(ollama.shows().len(), 1);

    ollama.show(window(8192));
    assert_eq!(client.limits().await.expect("its limits"), shared(8192));
}

#[tokio::test]
async fn callers_that_ask_at_once_share_one_request_for_the_limits() {
    let ollama = Ollama::showing(Answer::Held).await;
    let client = llama3(&ollama);
    let releasing = async {
        ollama.arrived(SHOW, 1).await;
        settle().await;
        ollama.release(window(4096));
    };
    let (first, second, ()) =
        soon(async { tokio::join!(client.limits(), client.limits(), releasing) }).await;
    assert_eq!(first.expect("its limits"), shared(4096));
    assert_eq!(second.expect("its limits"), shared(4096));
    assert_eq!(ollama.shows().len(), 1);
}

#[tokio::test]
async fn a_caller_cancelled_while_the_limits_are_being_learned_leaves_at_once_and_the_others_still_get_them()
 {
    let ollama = Ollama::showing(Answer::Held).await;
    let client = Arc::new(llama3(&ollama));
    let leaving = tokio::spawn({
        let client = Arc::clone(&client);
        async move { client.generate_text("p", 100, 0.0).await }
    });
    ollama.arrived(SHOW, 1).await;
    let staying = tokio::spawn(async move { client.limits().await });
    leaving.abort();
    let left = soon(leaving).await.expect_err("it was cancelled");
    assert!(left.is_cancelled(), "{left}");

    // What is learned once for every caller is not one caller's to end: the request is still open.
    settle().await;
    assert!(!ollama.was_left());
    ollama.release(window(4096));
    let limits = soon(staying).await.expect("the caller that stayed");
    assert_eq!(limits.expect("its limits"), shared(4096));
    assert_eq!(ollama.shows().len(), 1);
    assert!(ollama.generations().is_empty());
}

#[tokio::test]
async fn the_request_for_the_limits_gives_up_after_five_minutes() {
    let ollama = Ollama::showing(Answer::Held).await;
    let client = llama3(&ollama);
    let asking = tokio::spawn(async move { client.limits().await });
    ollama.arrived(SHOW, 1).await;
    pass(10, Duration::from_secs(29)).await;
    assert!(!asking.is_finished());
    pass(4, Duration::from_secs(5)).await;
    let failure = soon(asking)
        .await
        .expect("the asking")
        .expect_err("nothing answered");
    let cause = failure
        .source()
        .and_then(|cause| cause.downcast_ref::<reqwest::Error>())
        .expect("what ended it");
    assert!(cause.is_timeout(), "{cause:?}");
}
