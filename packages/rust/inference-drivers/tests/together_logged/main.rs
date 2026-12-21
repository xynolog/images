//! The lines the Together driver writes to its process's log of what only it
//! reads of an answer, against their rows of Protocol's `worker/messages`
//! (O2). `tests/driver_cases` holds which lines each answer and each list of
//! models is told by, and `tests/anthropic_logged` the values of those every
//! hosted driver writes.
//!
//! One test generates and writes what the driver writes, and the other reads
//! what that one wrote, run alone (`xynolog_logging::testing`).

#![cfg(feature = "together")]

#[path = "../together/api.rs"]
mod api;
#[allow(dead_code)]
#[path = "../support/stand_in.rs"]
mod stand_in;

use std::path::Path;

use serde_json::{Value, json};
use xynolog::protocol_data::worker_messages;
use xynolog_inference::catalogue::ModelFacts;
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::together::TogetherInferenceClient;
use xynolog_logging::testing::{line_of, logged_by, logging};

use api::{Reply, Together, choice, replied, reply};

/// A line: its row, what fills the names in the row's fields beside the
/// model's and the provider's, and the facts it carries.
type Line = (&'static str, Vec<(&'static str, &'static str)>, Value);

/// A model, whether its thinking was turned off, what it is answered with,
/// and the lines that say so.
type Told = (&'static str, bool, Reply, Vec<Line>);

/// Four code points, in more units and more bytes.
const THOUGHT: &str = "“é”🗼";

fn expected() -> Vec<Told> {
    let answered = |length| -> Line {
        let facts = vec![("textLength", length), ("stopReason", "end_turn")];
        ("answered", facts, json!({"providerRequestId": "played-1"}))
    };
    let thought = |chars| -> Line {
        (
            "together-thinking",
            vec![("thinkingChars", chars)],
            json!({}),
        )
    };
    let empty = |stop_reason, chars: Value| -> Line {
        let facts = vec![("stopReason", stop_reason)];
        ("together-empty", facts, json!({"thinkingChars": chars}))
    };
    let thinking = |text: &str, named: &str| reply(text).with(named, json!(THOUGHT));
    vec![
        ("answered", true, reply("“é” 🗼."), vec![answered("6")]),
        (
            "thought-all-the-same",
            true,
            thinking("ok", "reasoning"),
            vec![thought("4"), answered("2")],
        ),
        (
            "thought-under-both-names",
            true,
            thinking("ok", "reasoning").with("reasoning_content", json!("and")),
            vec![thought("7"), answered("2")],
        ),
        (
            "thought-of-nothing",
            true,
            reply("ok")
                .with("reasoning", json!(""))
                .with("reasoning_content", Value::Null),
            vec![answered("2")],
        ),
        (
            "thought-as-it-may",
            false,
            thinking("ok", "reasoning_content"),
            vec![answered("2")],
        ),
        (
            "thought-and-nothing-else",
            true,
            thinking("", "reasoning_content").stopped(json!("length")),
            vec![thought("4"), empty("max_tokens", json!(4))],
        ),
        (
            "thought-as-it-may-and-nothing-else",
            false,
            thinking("", "reasoning"),
            vec![empty("end_turn", json!(4))],
        ),
        (
            "empty",
            false,
            reply(""),
            vec![empty("end_turn", Value::Null)],
        ),
        (
            "several",
            false,
            replied(json!([choice("one"), choice("another")])),
            vec![(
                "several",
                vec![("stopReason", "end_turn"), ("count", "2")],
                json!({}),
            )],
        ),
        (
            // None of several is read, the first's thinking neither.
            "several-that-thought",
            true,
            replied(json!([choice("one"), choice("another")])).with("reasoning", json!(THOUGHT)),
            vec![(
                "several",
                vec![("stopReason", "end_turn"), ("count", "2")],
                json!({}),
            )],
        ),
    ]
}

/// What this test writes is read by the next one.
#[tokio::test]
async fn generations_are_written_to_the_log() {
    logging();
    for (model, thinking_off, answer, _) in expected() {
        let facts = ModelFacts {
            context_tokens: 262_144,
            max_input_tokens: None,
            max_output_tokens: 16_384,
            accepts_temperature: None,
            structured_output: None,
            thinking_off,
            efforts: Vec::new(),
            least_budget: None,
        };
        let played = Together::stood_in().await;
        played.script([answer]);
        let client = TogetherInferenceClient::new(model, &played.origin, "played", &facts)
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
    for (model, _, _, lines) in expected() {
        for (name, mut facts, carried) in lines {
            let row = rows
                .iter()
                .find(|row| row.name == name)
                .unwrap_or_else(|| panic!("the table has no row {name}"));
            facts.extend([("model", model), ("provider", "together")]);
            let carried = carried.as_object().expect("facts, by name").clone();
            to_write.push(line_of(row, &facts, carried));
        }
    }
    let mut written = logged_by("generations_are_written_to_the_log");
    // That each was asked is the other driver's test's.
    written.retain(|line| line["level"] != "debug");
    assert_eq!(written, to_write);
}
