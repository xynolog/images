//! The mock: a client that answers from the replies it was given, and
//! keeps the calls made of it, with each behaviour a
//! service's tests rely on.

use std::future::Future;
use std::task::{Context, Waker};

use serde_json::{Map, Value, json};
use xynolog::service_texts::{
    worker_messages_details_not_array, worker_messages_details_not_json,
    worker_messages_errors_unreadable,
};
use xynolog::types::{InferenceLimits, InferenceProvider};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::mock::{Call, MockInferenceClient, Replies};

fn limits() -> Limits {
    Limits {
        wire: InferenceLimits {
            context_tokens: 100,
            max_output_tokens: 50,
            accepts_temperature: None,
        },
        output_tokens_per_hour: None,
    }
}

fn call(
    prompt: &str,
    max_tokens: u64,
    temperature: f64,
    schema: Option<&Map<String, Value>>,
) -> Call {
    Call {
        prompt: prompt.to_owned(),
        max_tokens,
        temperature,
        element_schema: schema.cloned(),
    }
}

fn element() -> Map<String, Value> {
    let Value::Object(element) =
        json!({"type": "object", "properties": {"exact": {"type": "string"}}})
    else {
        panic!("an object");
    };
    element
}

#[tokio::test]
async fn it_answers_with_what_it_was_given_and_counts_no_tokens_and_keeps_the_call() {
    let client = MockInferenceClient::new(Replies::of("Test response", "end_turn"), limits());
    let answered = client
        .generate_text("Test prompt", 1000, 0.8)
        .await
        .expect("an answer");
    assert_eq!(
        answered,
        InferenceResponse {
            text: "Test response".to_owned(),
            stop_reason: "end_turn".to_owned(),
            usage: None,
        }
    );
    assert_eq!(client.calls(), [call("Test prompt", 1000, 0.8, None)]);
}

#[tokio::test]
async fn its_replies_are_taken_in_order_each_with_its_stop_reason_and_the_last_is_given_again() {
    let client = MockInferenceClient::new(
        Replies::of("Response 1", "max_tokens").then("Response 2", "end_turn"),
        limits(),
    );
    let mut answers = Vec::new();
    for prompt in ["First call", "Second call", "Third call"] {
        let answered = client
            .generate_text(prompt, 500, 0.7)
            .await
            .expect("an answer");
        answers.push((answered.text, answered.stop_reason));
    }
    assert_eq!(
        answers,
        [
            ("Response 1".to_owned(), "max_tokens".to_owned()),
            ("Response 2".to_owned(), "end_turn".to_owned()),
            ("Response 2".to_owned(), "end_turn".to_owned()),
        ]
    );
    let prompts: Vec<String> = client.calls().into_iter().map(|call| call.prompt).collect();
    assert_eq!(prompts, ["First call", "Second call", "Third call"]);
}

#[tokio::test]
async fn calls_made_at_once_are_each_answered_and_each_kept() {
    let client = MockInferenceClient::new(Replies::of("Response", "end_turn"), limits());
    let (first, second, third) = tokio::join!(
        client.generate_text("Prompt 1", 500, 0.7),
        client.generate_text("Prompt 2", 500, 0.7),
        client.generate_text("Prompt 3", 500, 0.7),
    );
    for answered in [first, second, third] {
        assert_eq!(answered.expect("an answer").text, "Response");
    }
    let mut prompts: Vec<String> = client.calls().into_iter().map(|call| call.prompt).collect();
    prompts.sort();
    assert_eq!(prompts, ["Prompt 1", "Prompt 2", "Prompt 3"]);
}

#[tokio::test]
async fn a_call_is_kept_as_it_was_made() {
    let long = "a".repeat(10_000);
    let made: [(&str, u64, f64); 8] = [
        ("Test", 0, 0.7),
        ("Test", 100_000, 0.7),
        ("Test", 500, 0.0),
        ("Test", 500, 1.0),
        ("", 500, 0.7),
        (&long, 500, 0.7),
        (
            "Hello\\n\\nWorld\\t\"quotes\"\\n'single'\\n${variable}\\n`backticks`",
            500,
            0.7,
        ),
        ("Hello 世界 🌍 emoji", 500, 0.7),
    ];
    for (prompt, max_tokens, temperature) in made {
        let client = MockInferenceClient::new(Replies::of("Response", "end_turn"), limits());
        client
            .generate_text(prompt, max_tokens, temperature)
            .await
            .expect("an answer");
        assert_eq!(
            client.calls(),
            [call(prompt, max_tokens, temperature, None)]
        );
    }
}

#[tokio::test]
async fn a_structured_call_reads_its_reply_as_a_driver_does_and_keeps_the_schema_it_was_asked_with()
{
    let element = element();
    let client = MockInferenceClient::new(
        Replies::of(r#"[{"exact":"Paris"}]"#, "end_turn")
            .then("not json", "max_tokens")
            .then(r#"{"entities": []}"#, "end_turn"),
        limits(),
    );
    assert_eq!(
        client
            .generate_structured("p", 100, 0.0, &element)
            .await
            .expect("the array"),
        StructuredResponse {
            items: vec![json!({"exact": "Paris"})],
            stop_reason: "end_turn".to_owned(),
            usage: None,
        }
    );
    // A reply that is not a JSON array fails as a real driver's does: a test asks for the failure by giving the reply.
    let unread = [
        (worker_messages_details_not_json(), "max_tokens"),
        (worker_messages_details_not_array("object"), "end_turn"),
    ];
    for (detail, stop_reason) in unread {
        match client.generate_structured("p", 100, 0.0, &element).await {
            Err(InferenceError::StructuredRead(unreadable)) => {
                assert_eq!(
                    unreadable.to_string(),
                    worker_messages_errors_unreadable(&detail, stop_reason)
                );
                assert_eq!(unreadable.stop_reason, stop_reason);
            }
            other => panic!("not a StructuredRead failure: {other:?}"),
        }
    }
    assert_eq!(
        client.calls(),
        [
            call("p", 100, 0.0, Some(&element)),
            call("p", 100, 0.0, Some(&element)),
            call("p", 100, 0.0, Some(&element)),
        ]
    );
}

#[tokio::test]
async fn its_limits_are_the_ones_it_was_given_its_rate_with_them() {
    let given = Limits {
        wire: InferenceLimits {
            context_tokens: 8192,
            max_output_tokens: 8192,
            accepts_temperature: Some(true),
        },
        output_tokens_per_hour: Some(3_600_000_000),
    };
    let client = MockInferenceClient::new(Replies::of("x", "end_turn"), given.clone());
    assert_eq!(client.limits().await.expect("its limits"), given);
}

#[tokio::test]
async fn it_holds_a_reply_to_a_schema_and_keeps_no_call_that_asks() {
    let client = MockInferenceClient::new(Replies::of("x", "end_turn"), limits());
    client.holds_to_a_schema().await.expect("it holds one");
    assert!(client.calls().is_empty());
}

#[tokio::test]
async fn set_replies_replaces_the_replies_and_starts_from_the_first_and_keeps_the_calls() {
    let client = MockInferenceClient::new(
        Replies::of("one", "end_turn").then("two", "end_turn"),
        limits(),
    );
    client.generate_text("a", 1, 0.0).await.expect("an answer");
    client.set_replies(Replies::of("three", "max_tokens").then("four", "end_turn"));
    let mut answers = Vec::new();
    for prompt in ["b", "c"] {
        let answered = client
            .generate_text(prompt, 1, 0.0)
            .await
            .expect("an answer");
        answers.push((answered.text, answered.stop_reason));
    }
    assert_eq!(
        answers,
        [
            ("three".to_owned(), "max_tokens".to_owned()),
            ("four".to_owned(), "end_turn".to_owned()),
        ]
    );
    // The calls already made are kept: replacing the replies is not a reset.
    let prompts: Vec<String> = client.calls().into_iter().map(|call| call.prompt).collect();
    assert_eq!(prompts, ["a", "b", "c"]);
}

#[tokio::test]
async fn a_call_dropped_while_it_waits_is_not_kept() {
    // A real driver waits on its provider, so a caller dropped while it waits is dropped inside the call. The mock
    // has nothing to wait on, and gives the runtime one turn so that the same is true of it.
    let client = MockInferenceClient::new(Replies::of("fine", "end_turn"), limits());
    let element = element();
    let mut context = Context::from_waker(Waker::noop());
    let mut text = Box::pin(client.generate_text("p", 100, 0.0));
    assert!(text.as_mut().poll(&mut context).is_pending());
    drop(text);
    let mut structured = Box::pin(client.generate_structured("p", 100, 0.0, &element));
    assert!(structured.as_mut().poll(&mut context).is_pending());
    drop(structured);
    assert!(client.calls().is_empty(), "{:?}", client.calls());
    // A call nobody dropped is answered.
    let answered = client
        .generate_text("p", 100, 0.0)
        .await
        .expect("an answer");
    assert_eq!(answered.text, "fine");
}

#[test]
fn it_says_it_is_ollamas_mock_model_asked_one_call_at_a_time_and_not_counted() {
    let client = MockInferenceClient::new(Replies::of("x", "end_turn"), limits());
    assert_eq!(
        (
            client.provider(),
            client.model_id(),
            client.max_concurrency(),
            client.verify_detection_yield(),
            client.sends_temperature(),
        ),
        (InferenceProvider::Ollama, "mock-model", 1, false, true)
    );
}
