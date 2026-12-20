//! A generation the provider refuses, leaves unanswered, or says failed: what
//! the failure says, and what is not asked again (F3, F10, F11, F15). When a
//! request is asked again, and how long is waited first, is held by the
//! cases of Protocol's `inference/driver-cases` (`tests/driver_cases`).

use std::error::Error;

use axum::body::Bytes;
use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_errors_generation_failed, worker_messages_stop_details_explanation,
};
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::anthropic::AnthropicInferenceClient;

use crate::api::{Anthropic, event, reply, streaming};
use crate::stand_in::{Answer, Ended, saying};
use crate::{
    CALLED, LONG, MODEL, STREAMED, WHOLE, at_once, both_failures, driver, hurried, not_waited,
    refusal, refused_with, soon, text, unanswered,
};

#[tokio::test]
async fn a_refusal_is_asked_again_by_its_status_three_times_in_all_and_fails_with_it() {
    for (status, askings) in [
        (408, 3),
        (409, 3),
        (429, 3),
        (500, 3),
        (503, 3),
        (529, 3),
        (307, 1),
        (400, 1),
        (401, 1),
        (403, 1),
        (404, 1),
        (413, 1),
        (422, 1),
    ] {
        for max_tokens in [WHOLE, STREAMED] {
            let played = Anthropic::stood_in().await;
            played.script(vec![
                Anthropic::refused(status, "what the provider said");
                2 * askings
            ]);
            for (path, failure) in both_failures(&driver(&played), max_tokens).await {
                let failed = refused_with(failure);
                assert_eq!(failed.status, status, "{path}");
                assert_eq!(
                    failed.to_string(),
                    refusal(status, "what the provider said"),
                    "{path}"
                );
                // Its words are the provider's: nothing caused it here.
                assert!(failed.source().is_none());
            }
            let generations = played.generations();
            assert_eq!(generations.len(), 2 * askings, "{status}");
            // Each asking is the same request.
            for pair in generations[..askings].windows(2) {
                assert_eq!(pair[0], pair[1]);
            }
        }
    }
}

#[tokio::test]
async fn a_refusal_that_states_no_message_says_its_body_as_it_was_sent() {
    let sent = |body: Value| saying(400, &body);
    let said = [
        Answer::Said {
            status: 400,
            headers: vec![("content-type".to_owned(), "text/plain".to_owned())],
            body: Bytes::from("a proxy before the API refused it"),
        },
        sent(json!({"type": "error", "error": {"type": "invalid_request_error"}})),
        sent(json!({"type": "error", "error": {"message": ["not", "a", "text"]}})),
        sent(json!({"type": "error", "error": "no object"})),
        sent(json!(["no object"])),
        Answer::Said {
            status: 400,
            headers: Vec::new(),
            body: Bytes::new(),
        },
    ];
    for answer in said {
        let Answer::Said { ref body, .. } = answer else {
            unreachable!("each is an answer");
        };
        let body = String::from_utf8(body.to_vec()).expect("text");
        let played = Anthropic::stood_in().await;
        played.script([answer]);
        let failure = text(&driver(&played), WHOLE).await.expect_err("no text");
        let failed = refused_with(failure);
        assert_eq!(failed.status, 400);
        assert_eq!(failed.to_string(), refusal(400, &body));
    }
}

#[tokio::test]
async fn a_refusal_whose_body_does_not_all_come_is_a_refusal_by_its_status() {
    let played = Anthropic::stood_in().await;
    let begun = r#"{"type":"error","error":{"type":"authentication_error","mess"#;
    played.script([Answer::Streamed {
        status: 401,
        pieces: vec![Bytes::from(begun)],
        ended: Ended::Dropped,
    }]);
    let failure = text(&driver(&played), WHOLE).await.expect_err("no text");
    let failed = refused_with(failure);
    assert_eq!(failed.status, 401);
    assert_eq!(failed.to_string(), refusal(401, begun));
    assert_eq!(played.generations().len(), 1);
}

#[tokio::test]
async fn a_wait_of_over_two_minutes_is_not_waited_and_the_failure_says_it_as_it_was_stated() {
    let refusal = refusal(429, "over its rate");
    for (header, stated) in [
        ("retry-after", "121"),
        ("retry-after-ms", "120001"),
        ("retry-after", "600"),
        // The provider's own word that it may be asked again does not shorten the wait.
        ("x-should-retry", "121"),
    ] {
        let beside = match header {
            "x-should-retry" => vec![("retry-after", stated), ("x-should-retry", "true")],
            _ => vec![(header, stated)],
        };
        for max_tokens in [WHOLE, STREAMED] {
            let played = Anthropic::stood_in().await;
            played.script([Anthropic::told(429, "over its rate", &beside)]);
            let failure = soon(text(&driver(&played), max_tokens)).await;
            let failed = refused_with(failure.expect_err("no text"));
            assert_eq!(failed.status, 429);
            assert_eq!(
                failed.to_string(),
                not_waited(&refusal, beside[0].0, stated)
            );
            assert_eq!(played.generations().len(), 1);
        }
    }
}

#[tokio::test]
async fn a_wait_of_over_two_minutes_is_said_of_a_refusal_no_request_is_made_again_for() {
    let played = Anthropic::stood_in().await;
    played.script([Anthropic::told(403, "not you", &[("retry-after", "600")])]);
    let failure = text(&driver(&played), WHOLE).await.expect_err("no text");
    let failed = refused_with(failure);
    assert_eq!(failed.status, 403);
    assert_eq!(
        failed.to_string(),
        not_waited(&refusal(403, "not you"), "retry-after", "600")
    );
}

#[tokio::test(start_paused = true)]
async fn a_whole_answer_whose_connection_ends_partway_is_asked_for_again() {
    let played = Anthropic::stood_in().await;
    played.script([Answer::Streamed {
        status: 200,
        pieces: vec![Bytes::from(r#"{"type":"message","content":[{"type":"te"#)],
        ended: Ended::Dropped,
    }]);
    played.script([reply("ok")]);
    let answer = hurried(LONG, text(&driver(&played), WHOLE))
        .await
        .expect("text");
    assert_eq!(answer.text, "ok");
    assert_eq!(played.generations().len(), 2);
}

#[tokio::test]
async fn an_error_inside_a_stream_is_a_generation_that_failed_and_is_not_asked_again() {
    let begun = reply("[]").events(&json!(MODEL));
    let why = worker_messages_stop_details_explanation("Overloaded");
    for (error, code, why) in [
        (
            json!({"type": "overloaded_error", "message": "Overloaded"}),
            "overloaded_error",
            why.as_str(),
        ),
        (
            json!({"type": "overloaded_error", "message": ""}),
            "overloaded_error",
            "",
        ),
        (json!({"message": "Overloaded"}), "unknown", why.as_str()),
        (Value::Null, "unknown", ""),
    ] {
        for before in [0, 3] {
            let mut events = begun[..before].to_vec();
            events.push(json!({"type": "error", "error": error}));
            let played = Anthropic::stood_in().await;
            played.script([streaming(&events), streaming(&events)]);
            for (path, failure) in both_failures(&driver(&played), STREAMED).await {
                assert_eq!(
                    failure.to_string(),
                    worker_messages_errors_generation_failed(CALLED, code, why),
                    "{path}"
                );
                // Its words hold what the provider said, and nothing beneath them says it again.
                assert!(failure.source().is_none(), "{path}: {failure:?}");
                assert!(
                    matches!(failure, InferenceError::ProviderFailed(_)),
                    "{path}: {failure:?}"
                );
            }
            assert_eq!(played.generations().len(), 2);
        }
    }
}

#[tokio::test]
async fn a_stream_that_holds_an_event_that_is_not_json_is_a_failure_and_is_not_asked_again() {
    let mut pieces: Vec<Bytes> = reply("[]")
        .events(&json!(MODEL))
        .iter()
        .map(event)
        .collect();
    pieces.insert(
        3,
        Bytes::from("event: content_block_delta\ndata: {\"type\"\n\n"),
    );
    let played = Anthropic::stood_in().await;
    played.script([Answer::Streamed {
        status: 200,
        pieces,
        ended: Ended::Whole,
    }]);
    let failure = text(&driver(&played), STREAMED).await;
    unanswered(failure.expect_err("no text"));
    assert_eq!(played.generations().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_key_no_request_can_carry_fails_each_request_at_once_and_is_said_by_neither() {
    let played = Anthropic::stood_in().await;
    let unsendable = "played\nkey";
    let client =
        AnthropicInferenceClient::new(MODEL, &played.origin, unsendable).expect("a client is made");
    // Neither waits to be asked again.
    let failures = [
        at_once(client.limits()).await.expect_err("no limits"),
        at_once(text(&client, WHOLE)).await.expect_err("no text"),
    ];
    for failure in failures {
        let said = xynolog_logging::chain(&unanswered(failure));
        assert!(!said.contains("played\n") && !said.contains("key"));
    }
    assert!(played.asked().is_empty());
}

#[tokio::test]
async fn a_stream_that_ends_before_its_message_does_is_a_failure_and_is_not_asked_again() {
    let events = reply("[]").events(&json!(MODEL));
    let all_but_the_last = events.len() - 1;
    // Nothing of the message; some of its text; all of it but the event that says so.
    for sent in [0, 4, all_but_the_last] {
        for ended in [Ended::Whole, Ended::Dropped] {
            let played = Anthropic::stood_in().await;
            let partway = Answer::Streamed {
                status: 200,
                pieces: events[..sent].iter().map(event).collect(),
                ended,
            };
            played.script([partway.clone(), partway]);
            for (_, failure) in both_failures(&driver(&played), STREAMED).await {
                unanswered(failure);
            }
            assert_eq!(played.generations().len(), 2, "{sent} events, {ended:?}");
        }
    }
}
