//! The lines the Google driver writes to its process's log of what only it
//! reads of an answer, against their rows of Protocol's `worker/messages`
//! (O2). `tests/driver_cases` holds which lines each answer is told by, and
//! `tests/anthropic_logged` the values of those every hosted driver writes.
//!
//! One test generates and writes what the driver writes, and the other reads
//! what that one wrote, run alone (`xynolog_logging::testing`).

#![cfg(feature = "google")]

#[path = "../google/api.rs"]
mod api;
#[allow(dead_code)]
#[path = "../support/stand_in.rs"]
mod stand_in;

use std::path::Path;

use serde_json::{Value, json};
use xynolog::protocol_data::worker_messages;
use xynolog_inference::catalogue::ModelFacts;
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::google::GoogleInferenceClient;
use xynolog_logging::testing::{line_of, logged_by, logging};

use api::{Google, Reply, blocked, candidate, reply};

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
    let of_two = Reply {
        candidates: Some(vec![candidate("one"), candidate("another")]),
        ..reply("")
    };
    let thought = json!({"promptTokenCount": 10, "thoughtsTokenCount": 100});
    vec![
        (
            "answered",
            reply("“é” 🗼."),
            "answered",
            vec![("textLength", "6"), ("stopReason", "end_turn")],
            json!({"providerRequestId": "resp_played_1"}),
        ),
        (
            "empty",
            reply("").stopped("MAX_TOKENS").counted(thought),
            "google-empty",
            vec![("stopReason", "max_tokens")],
            json!({"thoughtsTokens": 100}),
        ),
        (
            "empty-of-thoughts-uncounted",
            reply(""),
            "google-empty",
            vec![("stopReason", "end_turn")],
            json!({"thoughtsTokens": null}),
        ),
        (
            "several",
            of_two,
            "several",
            vec![("stopReason", "end_turn"), ("count", "2")],
            json!({}),
        ),
        (
            "withheld",
            reply("ok").stopped("SAFETY"),
            "withheld",
            vec![("reason", "SAFETY")],
            json!({"category": null}),
        ),
        (
            "blocked",
            blocked("OTHER"),
            "withheld",
            vec![("reason", "OTHER")],
            json!({"category": null}),
        ),
    ]
}

/// What this test writes is read by the next one.
#[tokio::test]
async fn generations_are_written_to_the_log() {
    logging();
    let facts = ModelFacts {
        context_tokens: 1_048_576,
        max_input_tokens: None,
        max_output_tokens: 65_536,
        accepts_temperature: None,
        structured_output: None,
        thinking_off: false,
        efforts: Vec::new(),
        least_budget: None,
    };
    for (model, answer, ..) in expected() {
        let played = Google::stood_in().await;
        played.script([answer]);
        let client = GoogleInferenceClient::new(model, &played.origin, "played", &facts)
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
        facts.extend([("model", model), ("provider", "google")]);
        let carried = carried.as_object().expect("facts, by name").clone();
        to_write.push(line_of(row, &facts, carried));
    }
    let mut written = logged_by("generations_are_written_to_the_log");
    // That each was asked is the other driver's test's.
    written.retain(|line| line["level"] != "debug");
    assert_eq!(written, to_write);
}
