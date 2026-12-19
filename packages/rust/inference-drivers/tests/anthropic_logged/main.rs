//! The lines the Anthropic driver writes to its process's log, against the
//! rows of Protocol's `worker/messages` that are this driver's (O2).
//!
//! A process has one log, which is its output. So one test generates and
//! writes what the driver writes, and the other runs this program again for
//! that test alone and reads what it wrote.

#![cfg(feature = "anthropic")]

#[path = "../anthropic/api.rs"]
mod api;

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use axum::body::Bytes;
use serde_json::{Map, Value, json};
use xynolog::protocol_data::worker_messages;
use xynolog::service_texts::{worker_messages_details_not_json, worker_messages_errors_unreadable};
use xynolog::types::{LogFormat, LogLevel};
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::anthropic::AnthropicInferenceClient;

use api::{Answer, Anthropic, Reply, element, reply};

const WHOLE: u64 = 100;
const STREAMED: u64 = 64_000;
/// Eight characters, of more bytes.
const PROMPT: &str = "p “é” 🗼.";
const TEMPERATURE: f64 = 0.2;
/// An array cut off where it is no JSON.
const CUT_OFF: &str = "[“é” 🗼";

/// Each generation below, by the model it asks, and the lines it is to
/// write: the row of each, and its facts.
fn expected() -> Vec<(&'static str, Vec<(&'static str, Value)>)> {
    // The failure's words, and then the parser's, which say where the JSON broke.
    let unparsed = serde_json::from_str::<Value>(CUT_OFF).expect_err("no JSON");
    let asked = |max_tokens: u64| {
        json!({
            "promptLength": PROMPT.chars().count().to_string(),
            "maxTokens": max_tokens.to_string(),
            "temperature": TEMPERATURE,
        })
    };
    let answered =
        |request: Value| json!({"textLength": "6", "stopReason": "end_turn", "requestId": request});
    let empty = |stop_reason: &str, content_types: Value| json!({"stopReason": stop_reason, "contentTypes": content_types});
    let withheld = |category: Value| json!({"stopReason": "refusal", "category": category});
    vec![
        (
            "text",
            vec![
                ("anthropic-asked", asked(WHOLE)),
                ("anthropic-answered", answered(json!("req_played_1"))),
            ],
        ),
        (
            "text-streamed",
            vec![
                ("anthropic-asked", asked(STREAMED)),
                ("anthropic-answered", answered(json!("req_played_1"))),
            ],
        ),
        (
            "text-with-no-request-id",
            vec![
                ("anthropic-asked", asked(WHOLE)),
                (
                    "anthropic-answered",
                    json!({"textLength": "2", "stopReason": "unknown", "requestId": null}),
                ),
            ],
        ),
        (
            "array",
            vec![
                ("anthropic-asked-structured", asked(WHOLE)),
                (
                    "anthropic-answered-structured",
                    json!({"items": "2", "stopReason": "end_turn", "requestId": "req_played_1"}),
                ),
            ],
        ),
        (
            "array-unreadable",
            vec![
                ("anthropic-asked-structured", asked(WHOLE)),
                (
                    "unreadable",
                    json!({
                        "textLength": "6",
                        "stopReason": "end_turn",
                        "reason": format!(
                            "{}: {unparsed}",
                            worker_messages_errors_unreadable(
                                &worker_messages_details_not_json(),
                                "end_turn",
                            )
                        ),
                    }),
                ),
            ],
        ),
        (
            "array-empty",
            vec![
                ("anthropic-asked-structured", asked(WHOLE)),
                (
                    "anthropic-empty",
                    empty("max_tokens", json!(["thinking", "text"])),
                ),
            ],
        ),
        (
            "text-empty",
            vec![
                ("anthropic-asked", asked(STREAMED)),
                ("anthropic-empty", empty("unknown", json!([]))),
            ],
        ),
        (
            "text-withheld",
            vec![
                ("anthropic-asked", asked(WHOLE)),
                ("withheld", withheld(json!("cyber"))),
            ],
        ),
        (
            "array-withheld",
            vec![
                ("anthropic-asked-structured", asked(STREAMED)),
                ("withheld", withheld(Value::Null)),
            ],
        ),
        // A model that is not asked for an array is asked nothing.
        ("array-unsupported", vec![]),
    ]
}

/// What answers the generation of `model`, and how many tokens it asks.
fn scripted(model: &str) -> (Option<api::Scripted>, u64) {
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
        "text" => (Some(reply("“é” 🗼.").into()), WHOLE),
        "text-streamed" => (Some(reply("“é” 🗼.").into()), STREAMED),
        "text-with-no-request-id" => {
            let answer = Answer::Said {
                status: 200,
                headers: Vec::new(),
                body: Bytes::from(r#"{"content":[{"type":"text","text":"ok"}]}"#),
            };
            (Some(answer.into()), WHOLE)
        }
        "array" => (Some(reply("[{}, {}]").into()), WHOLE),
        "array-unreadable" => (Some(reply(CUT_OFF).into()), WHOLE),
        "array-empty" => {
            let text = json!({"type": "text", "text": ""});
            (
                Some(empty(vec![thought, text], Some("max_tokens")).into()),
                WHOLE,
            )
        }
        "text-empty" => (Some(empty(Vec::new(), None).into()), STREAMED),
        "text-withheld" => (Some(withheld(cyber).into()), WHOLE),
        "array-withheld" => (Some(withheld(Value::Null).into()), STREAMED),
        "array-unsupported" => (None, WHOLE),
        other => panic!("nothing is scripted for {other}"),
    }
}

/// What this test writes is read by the next one.
#[tokio::test]
async fn generations_are_written_to_the_log() {
    xynolog_logging::initialize(LogLevel::Debug, LogFormat::Json);
    for (model, _) in expected() {
        let played = Anthropic::stood_in().await;
        if model == "array-unsupported" {
            let mut info = api::model_info(200_000, 64_000);
            info["capabilities"] = Value::Null;
            played.set_model(api::saying(200, &info));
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

    let program = std::env::current_exe().expect("this program");
    let ran = Command::new(program)
        .args([
            "generations_are_written_to_the_log",
            "--exact",
            "--nocapture",
        ])
        .output()
        .expect("this program runs");
    let wrote = String::from_utf8(ran.stdout).expect("text");
    assert!(ran.status.success(), "{wrote}");
    // The test runner writes what it runs on the line the first of them begins on.
    let mut lines: Vec<Map<String, Value>> = wrote
        .lines()
        .filter_map(|line| line.find('{').map(|begun| &line[begun..]))
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|_| panic!("no line of a log: {line}"))
        })
        .collect();
    for line in &mut lines {
        line.remove("timestamp").expect("when it was written");
    }

    let mut seen = BTreeSet::new();
    let mut to_write = Vec::new();
    for (model, written) in expected() {
        for (name, facts) in written {
            let row = rows
                .iter()
                .find(|row| row.name == name)
                .unwrap_or_else(|| panic!("the table has no row {name}"));
            let Value::Object(mut line) = facts else {
                panic!("the facts of {name} are no object");
            };
            line.insert("model".to_owned(), json!(model));
            // The facts above are each of the row's, and none beside.
            let stated: BTreeSet<&str> = row
                .fields
                .keys()
                .map(String::as_str)
                .chain(row.carries.iter().map(String::as_str))
                .collect();
            let said: BTreeSet<&str> = line.keys().map(String::as_str).collect();
            assert_eq!(said, stated, "{name}");
            line.insert("level".to_owned(), json!(row.level.as_str()));
            line.insert("message".to_owned(), json!(row.message));
            to_write.push(line);
            seen.insert(name);
        }
    }
    assert_eq!(lines, to_write);

    // A row the table gains for this driver fails here until it is written.
    let this_drivers: BTreeSet<&str> = rows
        .iter()
        .map(|row| row.name.as_str())
        .filter(|name| name.starts_with("anthropic-") || ["withheld", "unreadable"].contains(name))
        .collect();
    assert_eq!(seen, this_drivers);
}
