//! The lines the Anthropic driver writes to its process's log, against the
//! rows of Protocol's `worker/messages` that are this driver's (O2).
//!
//! One test generates and writes what the driver writes, and the other reads
//! what that one wrote, run alone (`xynolog_logging::testing`).

#![cfg(feature = "anthropic")]

#[path = "../anthropic/api.rs"]
mod api;
#[path = "../support/lines.rs"]
mod lines;
#[allow(dead_code)]
#[path = "../support/stand_in.rs"]
mod stand_in;

use std::collections::BTreeSet;
use std::path::Path;

use axum::body::Bytes;
use serde_json::{Map, Value, json};
use xynolog::protocol_data::worker_messages;
use xynolog::service_texts::{
    worker_messages_details_not_json, worker_messages_errors_generation_unanswered,
    worker_messages_errors_unreadable,
};
use xynolog::types::InferenceProvider;
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::anthropic::AnthropicInferenceClient;
use xynolog_logging::testing::{line_of, logged_by, logging};

use api::{Anthropic, AnthropicApi, Reply, reply, streaming};
use lines::of_a_driver;
use stand_in::{Answer, Scripted, element, saying};

const WHOLE: u64 = 100;
const STREAMED: u64 = 64_000;
/// Eight characters, of more bytes.
const PROMPT: &str = "p “é” 🗼.";
const TEMPERATURE: f64 = 0.2;
/// An array cut off where it is no JSON.
const CUT_OFF: &str = "[“é” 🗼";

/// A line: its row's name, what fills the names in the row's fields beside
/// the model's, and the facts it carries.
type Expected = (&'static str, Vec<(&'static str, &'static str)>, Value);

/// Each generation below, by the model it asks, and the lines it is to
/// write.
fn expected() -> Vec<(&'static str, Vec<Expected>)> {
    // The failure's words, and then the parser's, which say where the JSON broke.
    let unparsed = serde_json::from_str::<Value>(CUT_OFF).expect_err("no JSON");
    let unreadable =
        worker_messages_errors_unreadable(&worker_messages_details_not_json(), "end_turn");
    let asked = |row, max_tokens| {
        let facts = vec![("promptLength", "8"), ("maxTokens", max_tokens)];
        (row, facts, json!({"temperature": TEMPERATURE}))
    };
    let whole = |row| asked(row, "100");
    let streamed = |row| asked(row, "64000");
    let answered = |length, stop_reason, request: Value| {
        let facts = vec![("textLength", length), ("stopReason", stop_reason)];
        ("answered", facts, json!({"providerRequestId": request}))
    };
    let empty = |stop_reason, content_types: Value| {
        let facts = vec![("stopReason", stop_reason)];
        (
            "anthropic-empty",
            facts,
            json!({"contentTypes": content_types}),
        )
    };
    let withheld = |category: Value| {
        (
            "withheld",
            vec![("reason", "refusal")],
            json!({"category": category}),
        )
    };
    vec![
        (
            "text",
            vec![
                whole("asked"),
                answered("6", "end_turn", json!("req_played_1")),
            ],
        ),
        (
            "text-streamed",
            vec![
                streamed("asked"),
                answered("6", "end_turn", json!("req_played_1")),
            ],
        ),
        (
            "text-with-no-request-id",
            vec![whole("asked"), answered("2", "unknown", Value::Null)],
        ),
        (
            "array",
            vec![
                whole("asked-structured"),
                (
                    "answered-structured",
                    vec![("items", "2"), ("stopReason", "end_turn")],
                    json!({"providerRequestId": "req_played_1"}),
                ),
            ],
        ),
        (
            "array-unreadable",
            vec![
                whole("asked-structured"),
                (
                    "unreadable",
                    vec![("textLength", "6"), ("stopReason", "end_turn")],
                    json!({"reason": format!("{unreadable}: {unparsed}")}),
                ),
            ],
        ),
        (
            "array-empty",
            vec![
                whole("asked-structured"),
                empty("max_tokens", json!(["thinking", "text"])),
            ],
        ),
        (
            "text-empty",
            vec![streamed("asked"), empty("unknown", json!([]))],
        ),
        (
            "text-withheld",
            vec![whole("asked"), withheld(json!("cyber"))],
        ),
        (
            "array-withheld",
            vec![streamed("asked-structured"), withheld(Value::Null)],
        ),
        (
            "text-refused",
            vec![
                whole("asked"),
                (
                    "generation-refused",
                    vec![("status", "400"), ("message", "what the provider said")],
                    json!({}),
                ),
            ],
        ),
        // What is asked again is said once, by what came of it at last.
        (
            "text-refused-at-first",
            vec![
                whole("asked"),
                answered("2", "end_turn", json!("req_played_3")),
            ],
        ),
        (
            "text-unanswered",
            vec![
                streamed("asked"),
                (
                    "generation-unanswered",
                    vec![],
                    json!({"reason": format!(
                        "{}: the stream ended before its message did",
                        worker_messages_errors_generation_unanswered("text-unanswered", "Anthropic"),
                    )}),
                ),
            ],
        ),
        (
            "text-failed",
            vec![
                streamed("asked"),
                (
                    "generation-failed",
                    vec![("code", "overloaded_error")],
                    json!({}),
                ),
            ],
        ),
        (
            "array-not-an-object",
            vec![
                whole("asked-structured"),
                ("not-an-object", vec![], json!({})),
            ],
        ),
        // A model that is not asked for an array is asked nothing.
        ("array-unsupported", vec![]),
    ]
}

/// What answers each asking of the generation of `model`, and how many
/// tokens it asks.
fn scripted(model: &str) -> (Vec<Scripted<AnthropicApi>>, u64) {
    let thought = json!({"type": "thinking", "thinking": "Let me see.", "signature": "sig"});
    let empty = |content: Vec<Value>, stop_reason| Reply {
        content,
        stop_reason,
        ..reply("")
    };
    let withheld = |stop_details: Value| Reply {
        stop_details,
        ..reply("what it had written").stopped(Some("refusal"))
    };
    let cyber = json!({"type": "refusal", "category": "cyber", "explanation": null});
    match model {
        "text" => (vec![reply("“é” 🗼.").into()], WHOLE),
        "text-streamed" => (vec![reply("“é” 🗼.").into()], STREAMED),
        "text-with-no-request-id" => {
            let answer = Answer::Said {
                status: 200,
                headers: Vec::new(),
                body: Bytes::from(r#"{"content":[{"type":"text","text":"ok"}]}"#),
            };
            (vec![answer.into()], WHOLE)
        }
        "array" => (vec![reply("[{}, {}]").into()], WHOLE),
        "array-unreadable" => (vec![reply(CUT_OFF).into()], WHOLE),
        "array-empty" => {
            let text = json!({"type": "text", "text": ""});
            (
                vec![empty(vec![thought, text], Some("max_tokens")).into()],
                WHOLE,
            )
        }
        "text-empty" => (vec![empty(Vec::new(), None).into()], STREAMED),
        "text-withheld" => (vec![withheld(cyber).into()], WHOLE),
        "array-withheld" => (vec![withheld(Value::Null).into()], STREAMED),
        "text-refused" => (
            vec![Anthropic::refused(400, "what the provider said").into()],
            WHOLE,
        ),
        "text-refused-at-first" => {
            let refused = Anthropic::refused(529, "not now");
            (
                vec![refused.clone().into(), refused.into(), reply("ok").into()],
                WHOLE,
            )
        }
        "text-unanswered" => (vec![streaming(&[]).into()], STREAMED),
        "text-failed" => {
            let error = json!({"type": "overloaded_error", "message": "Overloaded"});
            let event = json!({"type": "error", "error": error});
            (vec![streaming(&[event]).into()], STREAMED)
        }
        "array-not-an-object" => {
            let answer = Answer::Said {
                status: 200,
                headers: Vec::new(),
                body: Bytes::from("<html>"),
            };
            (vec![answer.into()], WHOLE)
        }
        "array-unsupported" => (Vec::new(), WHOLE),
        other => panic!("nothing is scripted for {other}"),
    }
}

/// What this test writes is read by the next one.
#[tokio::test]
async fn generations_are_written_to_the_log() {
    logging();
    for (model, _) in expected() {
        let played = Anthropic::stood_in().await;
        if model == "array-unsupported" {
            let mut info = api::model_info(200_000, 64_000);
            info["capabilities"] = Value::Null;
            played.set_model(saying(200, &info));
        }
        let (answer, max_tokens) = scripted(model);
        played.script(answer);
        let client = AnthropicInferenceClient::new(model, &played.origin, "played")
            .expect("a client is made");
        // How it ended is the other tests' to hold.
        if model.starts_with("array") {
            let _ = client
                .generate_structured(PROMPT, max_tokens, TEMPERATURE, &element())
                .await;
        } else {
            let _ = client.generate_text(PROMPT, max_tokens, TEMPERATURE).await;
        }
    }
}

#[test]
fn each_line_is_at_the_level_in_the_words_and_with_the_facts_its_row_states() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let rows = worker_messages(&root)
        .expect("the Worker's messages")
        .logged;

    let mut seen = BTreeSet::new();
    let mut to_write: Vec<Map<String, Value>> = Vec::new();
    for (model, lines) in expected() {
        for (name, mut facts, carried) in lines {
            let row = rows
                .iter()
                .find(|row| row.name == name)
                .unwrap_or_else(|| panic!("the table has no row {name}"));
            facts.extend([("model", model), ("provider", "anthropic")]);
            let carried = carried.as_object().expect("facts, by name").clone();
            to_write.push(line_of(row, &facts, carried));
            seen.insert(name);
        }
    }
    assert_eq!(logged_by("generations_are_written_to_the_log"), to_write);

    // An answer of this provider's holds no more than the one asked for.
    assert_eq!(
        seen,
        of_a_driver(&rows, InferenceProvider::Anthropic, &["several"])
    );
}
