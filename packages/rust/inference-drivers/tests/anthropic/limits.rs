//! What is learned of a model, once, of the Models API: its two ceilings,
//! that it takes no temperature, and whether it holds a reply to a schema
//! (M3, M5, F13, F14).

use std::error::Error;

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_errors_limits_refused, worker_messages_errors_limits_unanswered,
    worker_messages_errors_limits_unstated, worker_messages_errors_no_structured_outputs,
    worker_messages_said_limits_from_anthropic,
};
use xynolog::types::InferenceLimits;
use xynolog_inference::client::{InferenceClient, Limits};
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::anthropic::AnthropicInferenceClient;

use crate::api::{Anthropic, model_info, reply};
use crate::stand_in::{Answer, Asks, Ended, saying};
use crate::{
    LONG, MODEL, PLAYED_KEY, WHOLE, driver, hurried, not_waited, refused_with, soon, structured,
    text, unanswered,
};

/// The limits of a model that reads `context` tokens and writes `output`.
fn limits(context: u64, output: u64) -> Limits {
    Limits {
        wire: InferenceLimits {
            accepts_temperature: Some(false),
            ..InferenceLimits::new(context, output)
        },
        output_tokens_per_hour: Some(128_000),
    }
}

/// What a failure says of limits refused with `status`, in the words
/// `message`.
fn limits_refusal(status: u16, message: &str) -> String {
    worker_messages_errors_limits_refused(
        MODEL,
        &worker_messages_said_limits_from_anthropic(),
        &status.to_string(),
        message,
    )
}

/// What a failure says of limits asked for and never answered.
fn limits_unanswered() -> String {
    worker_messages_errors_limits_unanswered(MODEL, &worker_messages_said_limits_from_anthropic())
}

#[tokio::test]
async fn it_learns_the_models_ceilings_of_the_models_api_once_and_keeps_them() {
    let played = Anthropic::stood_in().await;
    let client = driver(&played);
    for _ in 0..2 {
        assert_eq!(
            client.limits().await.expect("limits"),
            limits(200_000, 64_000)
        );
    }
    // Asked once, and of the Models API alone.
    assert_eq!(played.whats(), ["GET /v1/models/claude-x"]);
    let [asked] = &played.asked()[..] else {
        panic!("one request");
    };
    assert!(asked.body.is_empty());
    assert_eq!(asked.header("anthropic-version"), Some("2026-10-21"));
    let carried = asked.header("authorization") == Some(&format!("Bearer {PLAYED_KEY}"));
    assert!(carried, "the key is not carried as a bearer token");
    assert!(!asked.headers.contains_key("x-api-key"));
}

#[tokio::test]
async fn each_model_is_one_request_whose_path_holds_its_name_as_one_segment() {
    for (model, path) in [
        ("claude-sonnet-5", "GET /v1/models/claude-sonnet-5"),
        ("claude_5.1~x", "GET /v1/models/claude_5.1~x"),
        (
            "a model/of?ours#1",
            "GET /v1/models/a%20model%2Fof%3Fours%231",
        ),
    ] {
        let played = Anthropic::stood_in().await;
        // An address that ends in a slash is the same address.
        let address = format!("{}/", played.origin);
        let client =
            AnthropicInferenceClient::new(model, &address, PLAYED_KEY).expect("a client is made");
        assert_eq!(
            client.limits().await.expect("limits"),
            limits(200_000, 64_000)
        );
        assert_eq!(played.whats(), [path]);
    }
}

#[tokio::test]
async fn limits_the_provider_refuses_fail_by_its_status_and_its_words_and_are_not_kept() {
    let played = Anthropic::stood_in().await;
    let client = driver(&played);
    for status in [401, 404] {
        played.set_model(Anthropic::refused(status, "what the provider said"));
        let unlearned = refused_with(client.limits().await.expect_err("no limits"));
        assert_eq!(unlearned.status, status);
        assert_eq!(
            unlearned.to_string(),
            limits_refusal(status, "what the provider said")
        );
        assert!(unlearned.source().is_none());
    }
    // A later call asks again.
    played.set_model(saying(200, &model_info(1000, 100)));
    assert_eq!(client.limits().await.expect("limits"), limits(1000, 100));
    assert_eq!(played.asked_for(Asks::Model).len(), 3);
}

#[tokio::test(start_paused = true)]
async fn limits_whose_every_asking_ends_unanswered_fail_with_what_ended_the_last_and_no_status() {
    let played = Anthropic::stood_in().await;
    played.set_model(Answer::HungUp);
    let client = driver(&played);
    let unlearned = hurried(LONG, client.limits()).await.expect_err("no limits");
    assert_eq!(unanswered(unlearned).to_string(), limits_unanswered());
    assert_eq!(played.asked_for(Asks::Model).len(), 3);

    // It is not kept: the next call asks again.
    played.set_model(saying(200, &model_info(1000, 100)));
    assert_eq!(
        hurried(LONG, client.limits()).await.expect("limits"),
        limits(1000, 100)
    );
}

#[tokio::test(start_paused = true)]
async fn limits_whose_answer_ends_partway_are_asked_for_again() {
    let played = Anthropic::stood_in().await;
    let whole = model_info(200_000, 64_000).to_string();
    played.set_model(Answer::Streamed {
        status: 200,
        pieces: vec![whole[..whole.len() / 2].to_owned().into()],
        ended: Ended::Dropped,
    });
    let unlearned = hurried(LONG, driver(&played).limits())
        .await
        .expect_err("no limits");
    assert_eq!(unanswered(unlearned).to_string(), limits_unanswered());
    assert_eq!(played.asked_for(Asks::Model).len(), 3);
}

#[tokio::test]
async fn a_model_either_of_whose_ceilings_the_models_api_does_not_state_has_no_limits() {
    let stating = |member: &str, value: Option<Value>| {
        let mut info = model_info(200_000, 64_000);
        let stated = info.as_object_mut().expect("an object");
        stated.remove(member);
        if let Some(value) = value {
            stated.insert(member.to_owned(), value);
        }
        saying(200, &info)
    };
    let unstated = [
        ("no max_input_tokens", stating("max_input_tokens", None)),
        ("no max_tokens", stating("max_tokens", None)),
        (
            "a null max_input_tokens",
            stating("max_input_tokens", Some(Value::Null)),
        ),
        (
            "a null max_tokens",
            stating("max_tokens", Some(Value::Null)),
        ),
        (
            "a max_tokens that is no count",
            stating("max_tokens", Some(json!("many"))),
        ),
        (
            "an answer that is no object",
            saying(200, &json!(["claude-x"])),
        ),
        (
            "an answer that is not JSON",
            Answer::Said {
                status: 200,
                headers: Vec::new(),
                body: "<html>".into(),
            },
        ),
    ];
    for (stated, answer) in unstated {
        let played = Anthropic::stood_in().await;
        played.set_model(answer);
        match driver(&played).limits().await {
            Err(InferenceError::LimitsUnstated(unstated)) => assert_eq!(
                unstated.to_string(),
                worker_messages_errors_limits_unstated(
                    MODEL,
                    &worker_messages_said_limits_from_anthropic()
                ),
                "{stated}"
            ),
            other => panic!("{stated}: {other:?}"),
        }
        assert_eq!(played.asked_for(Asks::Model).len(), 1, "{stated}");
    }
}

#[tokio::test]
async fn callers_that_ask_at_once_share_one_discovery() {
    let played = Anthropic::stood_in().await;
    played.script([reply("[]"), reply("[]")]);
    let client = driver(&played);
    let (first, second, learned) = soon(async {
        tokio::join!(
            structured(&client, WHOLE),
            structured(&client, WHOLE),
            client.limits()
        )
    })
    .await;
    assert_eq!(first.expect("an array").items, Vec::<Value>::new());
    assert_eq!(second.expect("an array").items, Vec::<Value>::new());
    assert_eq!(learned.expect("limits"), limits(200_000, 64_000));
    assert_eq!(played.asked_for(Asks::Model).len(), 1);
}

#[tokio::test]
async fn text_asks_nothing_of_the_models_api_and_an_array_asks_once_for_every_later_call() {
    let played = Anthropic::stood_in().await;
    played.script([reply("ok"), reply("[]"), reply("[]"), reply("ok")]);
    let client = driver(&played);
    text(&client, WHOLE).await.expect("text");
    assert_eq!(played.whats(), ["POST /v1/messages"]);
    structured(&client, WHOLE).await.expect("an array");
    structured(&client, WHOLE).await.expect("an array");
    text(&client, WHOLE).await.expect("text");
    client.limits().await.expect("limits");
    assert_eq!(
        played.whats(),
        [
            "POST /v1/messages",
            "GET /v1/models/claude-x",
            "POST /v1/messages",
            "POST /v1/messages",
            "POST /v1/messages",
        ]
    );
}

#[tokio::test]
async fn whether_it_holds_a_reply_to_a_schema_is_asked_with_its_limits_and_kept_for_them() {
    let played = Anthropic::stood_in().await;
    played.script([reply("[]")]);
    let client = driver(&played);
    client.holds_to_a_schema().await.expect("it holds one");
    assert_eq!(played.whats(), ["GET /v1/models/claude-x"]);
    client.holds_to_a_schema().await.expect("it holds one");
    client.limits().await.expect("limits");
    structured(&client, WHOLE).await.expect("an array");
    assert_eq!(
        played.whats(),
        ["GET /v1/models/claude-x", "POST /v1/messages"]
    );
}

#[tokio::test]
async fn whether_it_holds_a_reply_to_a_schema_is_unanswered_where_its_limits_are_and_asked_again() {
    let played = Anthropic::stood_in().await;
    played.set_model(Anthropic::refused(404, "model: claude-x"));
    let client = driver(&played);
    let unlearned = refused_with(client.holds_to_a_schema().await.expect_err("no answer"));
    assert_eq!(unlearned.status, 404);
    assert_eq!(
        unlearned.to_string(),
        limits_refusal(404, "model: claude-x")
    );

    played.set_model(saying(200, &model_info(200_000, 64_000)));
    client.holds_to_a_schema().await.expect("it holds one");
    assert_eq!(played.asked_for(Asks::Model).len(), 2);
    assert!(played.generations().is_empty());
}

#[tokio::test]
async fn an_array_of_a_model_the_models_api_refuses_to_state_fails_by_its_status_and_the_next_asks_again()
 {
    let played = Anthropic::stood_in().await;
    played.set_model(Anthropic::refused(404, "model: claude-x"));
    played.script([reply("[]")]);
    let client = driver(&played);
    let unlearned = refused_with(structured(&client, WHOLE).await.expect_err("no array"));
    assert_eq!(unlearned.status, 404);
    assert_eq!(
        unlearned.to_string(),
        limits_refusal(404, "model: claude-x")
    );
    assert!(played.generations().is_empty());

    played.set_model(saying(200, &model_info(200_000, 64_000)));
    structured(&client, WHOLE).await.expect("an array");
    assert_eq!(played.asked_for(Asks::Model).len(), 2);
}

#[tokio::test]
async fn a_model_that_does_not_report_it_holds_a_reply_to_a_schema_is_asked_for_text_alone() {
    let reporting = |capabilities: Option<Value>| {
        let mut info = model_info(200_000, 64_000);
        let stated = info.as_object_mut().expect("an object");
        stated.remove("capabilities");
        if let Some(capabilities) = capabilities {
            stated.insert("capabilities".to_owned(), capabilities);
        }
        saying(200, &info)
    };
    let unsupported = [
        ("no capabilities", reporting(None)),
        ("null capabilities", reporting(Some(Value::Null))),
        (
            "no structured_outputs",
            reporting(Some(json!({"batch": {"supported": true}}))),
        ),
        (
            "structured_outputs not supported",
            reporting(Some(json!({"structured_outputs": {"supported": false}}))),
        ),
        (
            "a supported that is not true",
            reporting(Some(json!({"structured_outputs": {"supported": "true"}}))),
        ),
    ];
    for (reported, answer) in unsupported {
        let played = Anthropic::stood_in().await;
        played.set_model(answer);
        played.script([reply("It was never built.")]);
        let client = driver(&played);
        let asked_first = client.holds_to_a_schema().await;
        let asked_for_an_array = structured(&client, WHOLE).await.map(drop);
        for refused in [asked_first, asked_for_an_array] {
            match refused {
                Err(InferenceError::StructuredUnsupported(refused)) => assert_eq!(
                    refused.to_string(),
                    worker_messages_errors_no_structured_outputs(MODEL),
                    "{reported}"
                ),
                other => panic!("{reported}: {other:?}"),
            }
        }
        // It learned of the model, and asked it for nothing.
        assert_eq!(played.whats(), ["GET /v1/models/claude-x"], "{reported}");
        let answer = text(&client, WHOLE).await.expect("text");
        assert_eq!(answer.text, "It was never built.", "{reported}");
    }
}

#[tokio::test]
async fn a_models_api_that_says_to_wait_over_two_minutes_is_asked_once_and_the_failure_says_the_wait()
 {
    for (header, stated) in [("retry-after", "121"), ("retry-after-ms", "121000")] {
        let played = Anthropic::stood_in().await;
        played.set_model(Anthropic::told(429, "over its rate", &[(header, stated)]));
        let unlearned = soon(driver(&played).limits()).await.expect_err("no limits");
        let unlearned = refused_with(unlearned);
        assert_eq!(unlearned.status, 429);
        assert_eq!(
            unlearned.to_string(),
            not_waited(&limits_refusal(429, "over its rate"), header, stated)
        );
        assert_eq!(played.asked_for(Asks::Model).len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_models_api_that_says_to_wait_two_minutes_is_waited_for_and_asked_three_times_in_all() {
    let played = Anthropic::stood_in().await;
    played.set_model(Anthropic::told(
        429,
        "over its rate",
        &[("retry-after", "120")],
    ));
    let unlearned = hurried(LONG, driver(&played).limits())
        .await
        .expect_err("no limits");
    // A wait that was waited is not spoken of: the failure is the refusal's alone.
    assert_eq!(unlearned.to_string(), limits_refusal(429, "over its rate"));
    let at: Vec<_> = played
        .asked_for(Asks::Model)
        .iter()
        .map(|asked| asked.at)
        .collect();
    assert_eq!(at.len(), 3);
    for pair in at.windows(2) {
        let waited = (pair[1] - pair[0]).as_secs_f64();
        assert!((120.0..150.0).contains(&waited), "{waited}");
    }
}
