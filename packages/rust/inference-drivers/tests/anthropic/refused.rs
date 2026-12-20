//! A generation the provider refuses, or leaves unanswered: what is asked
//! again and how many times, how long is waited first, and what the failure
//! says (F3, F10, F11).

use std::error::Error;
use std::time::SystemTime;

use axum::body::Bytes;
use jiff::Timestamp;
use serde_json::{Value, json};
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::anthropic::AnthropicInferenceClient;

use crate::api::{Answer, Anthropic, Ended, event, refused, reply, saying, streaming, told};
use crate::{
    LONG, MODEL, SHORT, STREAMED, WHOLE, at_once, both_failures, driver, hurried, not_waited,
    refusal, refused_with, soon, structured, text, unanswered,
};

/// The seconds between each generation and the next.
fn waits(played: &Anthropic) -> Vec<f64> {
    let at: Vec<_> = played.messages().iter().map(|asked| asked.at).collect();
    at.windows(2)
        .map(|pair| (pair[1] - pair[0]).as_secs_f64())
        .collect()
}

/// The moment `seconds` from now, as a date in a header. A date states no
/// part of a second, so it is up to one second sooner.
fn seconds_from_now(seconds: i64) -> String {
    let moment = Timestamp::try_from(SystemTime::now()).expect("now")
        + jiff::SignedDuration::from_secs(seconds);
    moment.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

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
            played.script(vec![refused(status, "what the provider said"); 2 * askings]);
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
            headers: vec![("content-type", "text/plain".to_owned())],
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
async fn a_refusal_followed_by_an_answer_is_an_answer() {
    for max_tokens in [WHOLE, STREAMED] {
        let played = Anthropic::stood_in().await;
        played.script([refused(429, "the account is over its rate")]);
        played.script([reply("[]")]);
        let array = structured(&driver(&played), max_tokens).await;
        assert_eq!(array.expect("an array").items, Vec::<Value>::new());
        assert_eq!(played.generations().len(), 2);
    }
}

#[tokio::test(start_paused = true)]
async fn it_waits_at_least_375_and_then_750_milliseconds_or_as_long_as_the_provider_says() {
    let played = Anthropic::stood_in().await;
    played.script([told(529, "overloaded", &[]), told(500, "broken", &[])]);
    played.script([reply("first")]);
    played.script([told(429, "slow down", &[("retry-after", "1")])]);
    played.script([reply("second")]);
    played.script([told(429, "slow down", &[("retry-after-ms", "1250")])]);
    played.script([reply("third")]);
    let client = driver(&played);
    for answered in ["first", "second", "third"] {
        let answer = hurried(SHORT, text(&client, WHOLE)).await.expect("text");
        assert_eq!(answer.text, answered);
    }
    let waits = waits(&played);
    for (wait, least) in [
        (waits[0], 0.375),
        (waits[1], 0.75),
        (waits[3], 1.0),
        (waits[5], 1.25),
    ] {
        assert!((least..least + 3.0).contains(&wait), "{least}: {wait}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_wait_of_two_minutes_is_waited_and_the_request_made_again() {
    for (header, stated) in [("retry-after", "120"), ("retry-after-ms", "120000")] {
        let played = Anthropic::stood_in().await;
        played.script([told(429, "over its rate", &[(header, stated)])]);
        played.script([reply("answered at the second asking")]);
        let answer = hurried(LONG, text(&driver(&played), WHOLE))
            .await
            .expect("text");
        assert_eq!(answer.text, "answered at the second asking");
        let waits = waits(&played);
        assert!((120.0..150.0).contains(&waits[0]), "{waits:?}");
    }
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
            played.script([told(429, "over its rate", &beside)]);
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
    played.script([told(403, "not you", &[("retry-after", "600")])]);
    let failure = text(&driver(&played), WHOLE).await.expect_err("no text");
    let failed = refused_with(failure);
    assert_eq!(failed.status, 403);
    assert_eq!(
        failed.to_string(),
        not_waited(&refusal(403, "not you"), "retry-after", "600")
    );
}

#[tokio::test(start_paused = true)]
async fn a_date_the_provider_states_is_waited_for_within_two_minutes_and_not_when_it_is_later() {
    let before = Timestamp::now();
    let later = seconds_from_now(300);
    let played = Anthropic::stood_in().await;
    played.script([told(
        429,
        "over its rate",
        &[("retry-after", &seconds_from_now(60))],
    )]);
    played.script([reply("first")]);
    played.script([told(429, "over its rate", &[("retry-after", &later)])]);
    let client = driver(&played);
    let answer = hurried(LONG, text(&client, WHOLE)).await.expect("text");
    assert_eq!(answer.text, "first");
    let waited = waits(&played)[0];
    // The date is of the machine's own clock, so the wait is shorter by what
    // that clock went on before the driver read it. It is held to half a
    // minute all the same: `hurried` can make a driver's own short wait look
    // nearly that long.
    let went_on = Timestamp::now().duration_since(before).as_secs_f64();
    let least = (59.0 - went_on).max(30.0);
    assert!((least..90.0).contains(&waited), "{least}: {waited}");

    let failure = hurried(LONG, text(&client, WHOLE))
        .await
        .expect_err("no text");
    assert_eq!(
        refused_with(failure).to_string(),
        not_waited(&refusal(429, "over its rate"), "retry-after", &later)
    );
    assert_eq!(played.generations().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_date_already_past_is_waited_as_no_wait_at_all() {
    let played = Anthropic::stood_in().await;
    let past = seconds_from_now(-60);
    played.script(vec![told(529, "overloaded", &[("retry-after", &past)]); 3]);
    let failure = at_once(text(&driver(&played), WHOLE)).await;
    assert_eq!(refused_with(failure.expect_err("no text")).status, 529);
    assert_eq!(waits(&played), [0.0, 0.0]);
}

#[tokio::test(start_paused = true)]
async fn a_generation_whose_every_asking_ends_unanswered_is_asked_three_times_and_has_no_status() {
    for max_tokens in [WHOLE, STREAMED] {
        let played = Anthropic::stood_in().await;
        played.script([Answer::HungUp, Answer::HungUp, Answer::HungUp]);
        let failure = hurried(LONG, text(&driver(&played), max_tokens)).await;
        unanswered(failure.expect_err("no text"));
        assert_eq!(played.generations().len(), 3);
    }
}

#[tokio::test(start_paused = true)]
async fn a_generation_left_unanswered_and_then_answered_is_an_answer() {
    let played = Anthropic::stood_in().await;
    played.script([Answer::HungUp]);
    played.script([reply("ok")]);
    let answer = hurried(LONG, text(&driver(&played), WHOLE))
        .await
        .expect("text");
    assert_eq!(answer.text, "ok");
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
async fn an_error_inside_a_stream_is_no_refusal_by_a_status_and_is_not_asked_again() {
    let error = json!({
        "type": "error",
        "error": {"type": "overloaded_error", "message": "Overloaded"},
    });
    let begun = reply("[]").events(&json!(MODEL));
    for before in [0, 3] {
        let mut events = begun[..before].to_vec();
        events.push(error.clone());
        let played = Anthropic::stood_in().await;
        played.script([streaming(&events), streaming(&events)]);
        for (path, failure) in both_failures(&driver(&played), STREAMED).await {
            // The status it came under is a 200, which refuses nothing.
            let failed = unanswered(failure);
            let cause = failed.source().expect("the error").to_string();
            for said in ["overloaded_error", "Overloaded"] {
                assert!(cause.contains(said), "{path}: {cause}");
            }
        }
        assert_eq!(played.generations().len(), 2);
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
