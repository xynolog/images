//! The lines the OpenAI driver writes to its process's log of what only it
//! reads of an answer, against their rows of Protocol's `worker/messages`
//! (O2). `tests/driver_cases` holds which lines each answer is told by, and
//! `tests/anthropic_logged` the values of those every hosted driver writes.
//!
//! One test generates and writes what the driver writes, and the other reads
//! what that one wrote, run alone (`xynolog_logging::testing`).

#![cfg(feature = "openai")]

#[path = "../openai/api.rs"]
mod api;
#[allow(dead_code)]
#[path = "../support/stand_in.rs"]
mod stand_in;

use std::path::Path;

use serde_json::{Value, json};
use xynolog::protocol_data::worker_messages;
use xynolog_inference::catalogue::ModelFacts;
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::openai::OpenAiInferenceClient;
use xynolog_logging::testing::{line_of, logged_by, logging};

use api::{
    OpenAi, Reply, failed, message, message_of, output_text, reasoning, refusal, replied, reply,
};

/// A model, what it is answered with, and the line that says so: its row,
/// what fills the names in the row's fields beside the model's and the
/// provider's, and the facts it carries.
type Told = (
    &'static str,
    Reply,
    &'static str,
    Vec<(&'static str, &'static str)>,
    Value,
);

fn expected() -> Vec<Told> {
    let named = json!({"providerRequestId": "req_played_1"});
    let two = message(&[output_text("one"), output_text("another")]);
    vec![
        (
            "answered",
            reply("“é” 🗼."),
            "answered",
            vec![("textLength", "6"), ("stopReason", "end_turn")],
            named,
        ),
        (
            "empty",
            replied(vec![reasoning(), message_of("commentary", "First.")]).cut_off(),
            "openai-empty",
            vec![("stopReason", "max_tokens")],
            json!({"outputTypes": ["reasoning", "message"]}),
        ),
        (
            "empty-of-everything",
            replied(Vec::new()),
            "openai-empty",
            vec![("stopReason", "end_turn")],
            json!({"outputTypes": []}),
        ),
        (
            "several",
            replied(vec![two]),
            "several",
            vec![("stopReason", "end_turn"), ("count", "2")],
            json!({}),
        ),
        (
            "refused",
            replied(vec![message(&[refusal("No.")])]),
            "withheld",
            vec![("reason", "refusal")],
            json!({"category": null}),
        ),
        (
            "blocked",
            failed(json!({"code": "invalid_prompt"})),
            "withheld",
            vec![("reason", "invalid_prompt")],
            json!({"category": null}),
        ),
        (
            "failed",
            failed(json!({"code": "server_error", "message": "It broke."})),
            "generation-failed",
            vec![("code", "server_error")],
            json!({}),
        ),
    ]
}

/// What this test writes is read by the next one.
#[tokio::test]
async fn generations_are_written_to_the_log() {
    logging();
    let facts = ModelFacts {
        context_tokens: 400_000,
        max_input_tokens: None,
        max_output_tokens: 128_000,
        accepts_temperature: None,
        structured_output: None,
        thinking_off: false,
        efforts: Vec::new(),
        least_budget: None,
    };
    for (model, answer, ..) in expected() {
        let played = OpenAi::stood_in().await;
        played.script([answer]);
        let client = OpenAiInferenceClient::new(model, &played.origin, "played", &facts)
            .expect("a client is made");
        // How it ended is the other tests' to hold.
        let _ = client.generate_text("p", 100, 0.0).await;
    }
}

#[test]
fn each_line_is_at_the_level_in_the_words_and_with_the_facts_its_row_states() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let rows = worker_messages(&root)
        .expect("the Worker's messages")
        .logged;
    let mut to_write = Vec::new();
    for (model, _, name, mut facts, carried) in expected() {
        let row = rows
            .iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("the table has no row {name}"));
        facts.extend([("model", model), ("provider", "openai")]);
        let carried = carried.as_object().expect("facts, by name").clone();
        to_write.push(line_of(row, &facts, carried));
    }
    let mut written = logged_by("generations_are_written_to_the_log");
    // That each was asked is the other driver's test's.
    written.retain(|line| line["level"] != "debug");
    assert_eq!(written, to_write);
}
