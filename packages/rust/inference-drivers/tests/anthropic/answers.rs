//! What the driver makes of an answer, whole or streamed: its text or its
//! array, why the model stopped, the tokens the provider counted, and the
//! answers that are failures (F4, F12, Y9).

use axum::body::Bytes;
use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_details_not_an_object,
    worker_messages_details_not_array, worker_messages_details_not_json,
    worker_messages_errors_unreadable, worker_messages_errors_withheld,
    worker_messages_stop_details_category, worker_messages_stop_details_explanation,
};
use xynolog_inference::client::TokenUsage;
use xynolog_inference::error::{InferenceError, StructuredReadError};

use crate::api::{Anthropic, Reply, event, reply, streaming};
use crate::stand_in::{Answer, Ended};
use crate::{STREAMED, WHOLE, both_failures, driver, structured, text};

/// `failure`, which is an answer that could not be read.
fn unread(failure: InferenceError) -> StructuredReadError {
    match failure {
        InferenceError::StructuredRead(unread) => unread,
        other => panic!("no answer that could not be read: {other:?}"),
    }
}

fn thinking(thought: &str) -> Value {
    json!({"type": "thinking", "thinking": thought, "signature": "sig_played"})
}

fn written(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

#[tokio::test]
async fn the_tokens_the_provider_counted_are_answered_on_both_paths_whole_or_streamed() {
    let counted = reply("[]").counted(json!({"input_tokens": 412, "output_tokens": 57}));
    let usage = Some(TokenUsage {
        input_tokens: 412,
        output_tokens: 57,
    });
    let played = Anthropic::stood_in().await;
    played.script(vec![counted; 4]);
    let client = driver(&played);
    for max_tokens in [WHOLE, STREAMED] {
        assert_eq!(text(&client, max_tokens).await.expect("text").usage, usage);
        let array = structured(&client, max_tokens).await.expect("an array");
        assert_eq!(array.usage, usage);
    }
}

#[tokio::test]
async fn the_last_count_of_a_stream_is_its_count() {
    // Each count of a stream is of everything so far, and any event that ends a message may restate either.
    let mut events = reply("hello").events(&json!(crate::MODEL));
    let stop = events.pop().expect("the last event");
    let counted = |usage: Value| json!({"type": "message_delta", "delta": {}, "usage": usage});
    events.extend([
        counted(json!({"input_tokens": 11, "output_tokens": 40})),
        counted(json!({"input_tokens": null, "output_tokens": null})),
        json!({"type": "message_delta", "delta": {}}),
        counted(json!({"output_tokens": 41})),
        stop,
    ]);
    let played = Anthropic::stood_in().await;
    played.script([streaming(&events)]);
    let answer = text(&driver(&played), STREAMED).await.expect("text");
    assert_eq!(
        answer.usage,
        Some(TokenUsage {
            input_tokens: 11,
            output_tokens: 41,
        })
    );
    // What an earlier event said of how it ended still stands.
    assert_eq!(answer.stop_reason, "end_turn");
}

#[tokio::test]
async fn no_tokens_are_answered_where_the_provider_did_not_count_both() {
    for usage in [
        json!({}),
        json!({"input_tokens": 412}),
        json!({"output_tokens": 57}),
    ] {
        let played = Anthropic::stood_in().await;
        played.script(vec![reply("[]").counted(usage.clone()); 4]);
        let client = driver(&played);
        for max_tokens in [WHOLE, STREAMED] {
            // Not known is not nothing: a zero would say the call cost nothing.
            let answer = text(&client, max_tokens).await.expect("text");
            assert_eq!(answer.usage, None, "{usage}");
            let array = structured(&client, max_tokens).await.expect("an array");
            assert_eq!(array.usage, None, "{usage}");
        }
    }
}

#[tokio::test]
async fn why_the_model_stopped_is_the_providers_word_for_it_or_unknown() {
    for (stop_reason, answered) in [
        (Some("end_turn"), "end_turn"),
        (Some("max_tokens"), "max_tokens"),
        (Some("stop_sequence"), "stop_sequence"),
        (None, "unknown"),
    ] {
        let played = Anthropic::stood_in().await;
        played.script(vec![reply("[]").stopped(stop_reason); 4]);
        let client = driver(&played);
        for max_tokens in [WHOLE, STREAMED] {
            let answer = text(&client, max_tokens).await.expect("text");
            assert_eq!(answer.stop_reason, answered);
            let array = structured(&client, max_tokens).await.expect("an array");
            assert_eq!(array.stop_reason, answered);
        }
    }
}

#[tokio::test]
async fn an_answer_is_its_text_and_not_what_the_model_thought_before_it() {
    let played = Anthropic::stood_in().await;
    let thought = Reply {
        content: vec![thinking("[1] is wrong."), written("[]")],
        ..reply("")
    };
    played.script(vec![thought; 4]);
    let client = driver(&played);
    for max_tokens in [WHOLE, STREAMED] {
        assert_eq!(text(&client, max_tokens).await.expect("text").text, "[]");
        let array = structured(&client, max_tokens).await.expect("an array");
        assert_eq!(array.items, Vec::<Value>::new());
    }
}

#[tokio::test]
async fn an_answer_with_nothing_in_it_is_a_failure_that_says_why_the_model_stopped() {
    // A model that reasons before it answers can spend the whole budget first. Cut off before its first
    // character is still cut off: the failure says so, and is not an empty text.
    for (said, content) in [
        ("an empty text", vec![written("")]),
        (
            "a thought alone",
            vec![thinking("Let me work through the text.")],
        ),
        ("no block", Vec::new()),
    ] {
        for (stop_reason, answered) in [(Some("max_tokens"), "max_tokens"), (None, "unknown")] {
            let played = Anthropic::stood_in().await;
            let empty = Reply {
                content: content.clone(),
                stop_reason,
                ..reply("")
            };
            played.script(vec![empty; 4]);
            let client = driver(&played);
            for max_tokens in [WHOLE, STREAMED] {
                for (path, failure) in both_failures(&client, max_tokens).await {
                    let unread = unread(failure);
                    assert_eq!(unread.stop_reason, answered, "{said}, {path}");
                    assert_eq!(
                        unread.to_string(),
                        worker_messages_errors_unreadable(
                            &worker_messages_details_empty(),
                            answered
                        ),
                        "{said}, {path}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn a_whole_answer_that_is_no_object_is_a_failure_that_says_so_and_one_with_nothing_in_it_says_that()
 {
    let no_object = worker_messages_details_not_an_object();
    for (body, detail) in [
        ("", no_object.clone()),
        ("<html>a proxy's page</html>", no_object.clone()),
        ("[]", no_object.clone()),
        ("null", no_object),
        (r#"{"type":"message"}"#, worker_messages_details_empty()),
    ] {
        let played = Anthropic::stood_in().await;
        let answer = Answer::Said {
            status: 200,
            headers: Vec::new(),
            body: Bytes::from(body),
        };
        played.script([answer.clone(), answer]);
        for (path, failure) in both_failures(&driver(&played), WHOLE).await {
            let unread = unread(failure);
            assert_eq!(unread.stop_reason, "unknown", "{path}: {body}");
            assert_eq!(
                unread.to_string(),
                worker_messages_errors_unreadable(&detail, "unknown"),
                "{path}: {body}"
            );
        }
        assert_eq!(played.generations().len(), 2);
    }
}

#[tokio::test]
async fn an_answer_that_is_not_the_array_is_a_failure_that_says_how() {
    let unreadable = [
        (
            r#"[{"exact":"\Villiam Crookes"},{"exact":""#,
            "end_turn",
            worker_messages_details_not_json(),
        ),
        // Cut off by its length: the same request is cut off the same way again, which the stop reason lets a worker know.
        (
            r#"[{"exact":"William Crookes","entityTy"#,
            "max_tokens",
            worker_messages_details_not_json(),
        ),
        (
            r#"{"entities": []}"#,
            "end_turn",
            worker_messages_details_not_array("object"),
        ),
        // Before it is read as JSON: an answer with nothing in it is its own failure.
        ("", "max_tokens", worker_messages_details_empty()),
    ];
    for (said, stop_reason, detail) in unreadable {
        let played = Anthropic::stood_in().await;
        played.script(vec![reply(said).stopped(Some(stop_reason)); 2]);
        let client = driver(&played);
        for max_tokens in [WHOLE, STREAMED] {
            let failure = structured(&client, max_tokens).await.expect_err("no array");
            let unread = unread(failure);
            assert_eq!(unread.stop_reason, stop_reason);
            assert_eq!(
                unread.to_string(),
                worker_messages_errors_unreadable(&detail, stop_reason)
            );
        }
    }
}

#[tokio::test]
async fn an_array_is_answered_as_it_was_said_and_one_with_nothing_in_it_is_an_answer() {
    let played = Anthropic::stood_in().await;
    played.script([
        reply("[]"),
        reply(r#"[{"exact":"the \"best\" café","entityType":"Place","prefix":"a"}]"#),
    ]);
    let client = driver(&played);
    // "The model found nothing" is a result, and no failure.
    let none = structured(&client, WHOLE).await.expect("an array");
    assert_eq!(none.items, Vec::<Value>::new());
    assert_eq!(none.stop_reason, "end_turn");
    let one = structured(&client, WHOLE).await.expect("an array");
    assert_eq!(
        one.items,
        [json!({"exact": "the \"best\" café", "entityType": "Place", "prefix": "a"})]
    );
}

#[tokio::test]
async fn an_answer_the_provider_withheld_is_a_failure_of_its_own_and_nothing_it_carried_is_answered()
 {
    let category = worker_messages_stop_details_category("cyber");
    let explanation = worker_messages_stop_details_explanation("This could enable harm.");
    let details = |category: Value, explanation: Value| json!({"type": "refusal", "category": category, "explanation": explanation});
    let cases = [
        (
            details(json!("cyber"), json!("This could enable harm.")),
            format!("{category}{explanation}"),
        ),
        (details(json!("cyber"), Value::Null), category.clone()),
        (details(json!("cyber"), json!("")), category),
        (
            details(Value::Null, json!("This could enable harm.")),
            explanation,
        ),
        (details(Value::Null, Value::Null), String::new()),
        (Value::Null, String::new()),
    ];
    for (stop_details, why) in cases {
        // What it had written is no answer, however much of one it looks like.
        for content in [vec![written(r#"[{"exact":"Paris"}]"#)], Vec::new()] {
            let played = Anthropic::stood_in().await;
            let withheld = Reply {
                content,
                stop_reason: Some("refusal"),
                stop_details: stop_details.clone(),
                ..reply("")
            };
            played.script(vec![withheld; 4]);
            let client = driver(&played);
            for max_tokens in [WHOLE, STREAMED] {
                for (path, failure) in both_failures(&client, max_tokens).await {
                    match failure {
                        InferenceError::ProviderWithheld(withheld) => {
                            assert_eq!(withheld.reason, "refusal", "{path}");
                            assert_eq!(
                                withheld.to_string(),
                                worker_messages_errors_withheld("refusal", &why),
                                "{path}"
                            );
                        }
                        other => panic!("{path}: {other:?}"),
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn a_stream_is_read_the_same_wherever_its_bytes_are_parted() {
    let said = "the “best” café\n\nin 東京 🗼";
    let mut events = reply(said).events(&json!(crate::MODEL));
    // What this driver knows nothing of is passed over: the API may add an event or a delta.
    events.insert(1, json!({"type": "a_later_event", "index": 0}));
    events.insert(
        3,
        json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": {"type": "a_later_delta", "text": "not the text"},
        }),
    );
    let whole = String::from_utf8(events.iter().flat_map(event).collect()).expect("text");
    // A line of a stream may end either way.
    for whole in [whole.clone(), whole.replace('\n', "\r\n")] {
        let whole = whole.as_bytes();
        for size in [1, 2, 3, 7, 64, whole.len()] {
            let played = Anthropic::stood_in().await;
            played.script([Answer::Streamed {
                status: 200,
                pieces: whole.chunks(size).map(Bytes::copy_from_slice).collect(),
                ended: Ended::Whole,
            }]);
            let answer = text(&driver(&played), STREAMED).await.expect("text");
            assert_eq!(answer.text, said, "in pieces of {size}");
            assert_eq!(answer.stop_reason, "end_turn");
        }
    }
}
