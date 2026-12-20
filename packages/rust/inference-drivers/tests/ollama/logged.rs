//! What the driver says in the log of each generation it asks for and of
//! what comes of it (O2), in the lines of Protocol's `worker/messages`.

use std::collections::BTreeSet;

use axum::http::StatusCode;
use serde_json::{Map, Value, json};
use xynolog::protocol_data::worker_messages;
use xynolog::service_texts::{
    worker_messages_details_not_array, worker_messages_errors_generation_unanswered,
    worker_messages_errors_unreadable,
};
use xynolog::types::InferenceProvider;
use xynolog_inference::client::InferenceClient;
use xynolog_logging::testing::{line_of, logged_by, logging};

use crate::lines::of_a_driver;
use crate::played::{Answer, Ollama, generated, refused, window};
use crate::{element, llama3, protocol};

/// Six code points, of more bytes.
const PROMPT: &str = "« é »🗼";

/// What this logs is read by the next test.
#[tokio::test]
async fn generations_that_end_each_way() {
    logging();
    let ollama = Ollama::scripted([
        generated("«é»", &json!({})),
        refused(503, r#"{"error":"busy"}"#),
        generated("", &json!({})),
        generated("", &json!({"done_reason": "length", "thinking": "«é»"})),
        generated(r#""«é»""#, &json!({})),
        generated("[]", &json!({"thinking": "x".repeat(500)})),
        Answer::Said(StatusCode::OK, "<html>".to_owned()),
        Answer::HungUp,
    ])
    .await;
    let client = llama3(&ollama);
    // How each ends is the other tests' to hold.
    for _ in 0..4 {
        let _ = client.generate_text(PROMPT, 100, 0.0).await;
    }
    for _ in 0..2 {
        let _ = client
            .generate_structured(PROMPT, 100, 0.3, &element())
            .await;
    }
    for _ in 0..2 {
        let _ = client.generate_text(PROMPT, 100, 0.0).await;
    }

    // None of these is asked for: each is over the window, or of a model whose window is not known.
    let _ = client.generate_text(PROMPT, 8192, 0.0).await;
    let unknown = Ollama::showing(window(0)).await;
    let _ = llama3(&unknown).generate_text(PROMPT, 100, 0.0).await;
}

#[test]
fn each_generation_asked_for_and_what_comes_of_it_is_said_in_its_rows_line() {
    let asked = |temperature: f64, structured: bool| {
        (
            "ollama-asked",
            vec![("promptLength", "6"), ("maxTokens", "100")],
            json!({"temperature": temperature, "structured": structured}),
        )
    };
    let answered = |length: &'static str| {
        (
            "ollama-answered",
            vec![("textLength", length), ("stopReason", "end_turn")],
            json!({}),
        )
    };
    let unreadable =
        worker_messages_errors_unreadable(&worker_messages_details_not_array("string"), "end_turn");
    let expected = [
        asked(0.0, false),
        answered("3"),
        asked(0.0, false),
        (
            "generation-refused",
            vec![("status", "503"), ("message", r#"{"error":"busy"}"#)],
            json!({}),
        ),
        asked(0.0, false),
        (
            "ollama-empty",
            vec![("stopReason", "end_turn")],
            json!({"thinkingChars": null}),
        ),
        asked(0.0, false),
        ("ollama-thinking", vec![("thinkingChars", "3")], json!({})),
        (
            "ollama-empty",
            vec![("stopReason", "max_tokens")],
            json!({"thinkingChars": 3}),
        ),
        asked(0.3, true),
        answered("5"),
        (
            "unreadable",
            vec![("textLength", "5"), ("stopReason", "end_turn")],
            json!({"reason": unreadable}),
        ),
        asked(0.3, true),
        ("ollama-thinking", vec![("thinkingChars", "500")], json!({})),
        answered("2"),
        asked(0.0, false),
        ("not-an-object", vec![], json!({})),
        asked(0.0, false),
        ("generation-unanswered", vec![], json!({"reason": null})),
    ];

    let rows = worker_messages(&protocol())
        .expect("the worker's messages")
        .logged;
    let mut said = BTreeSet::new();
    let expected: Vec<Map<String, Value>> = expected
        .into_iter()
        .map(|(name, mut facts, carried)| {
            let row = rows
                .iter()
                .find(|row| row.name == name)
                .unwrap_or_else(|| panic!("the worker's messages state no {name}"));
            said.insert(name);
            facts.extend([("model", "llama3"), ("provider", "ollama")]);
            line_of(
                row,
                &facts,
                carried.as_object().expect("facts, by name").clone(),
            )
        })
        .collect();
    let mut logged = logged_by("logged::generations_that_end_each_way");
    // Why a connection ended names the address it was made to, which is another at each run.
    let unanswered = worker_messages_errors_generation_unanswered("llama3", "Ollama");
    let reason = logged
        .last_mut()
        .and_then(|line| line.insert("reason".to_owned(), Value::Null));
    let reason = reason.expect("the last line says why");
    let reason = reason.as_str().expect("a reason is a text");
    let cause = reason.strip_prefix(&format!("{unanswered}: "));
    assert!(cause.is_some_and(|cause| !cause.is_empty()), "{reason}");
    assert_eq!(logged, expected);

    // Every other provider's driver says these; this one says a generation asked for and answered in lines of its
    // own, and no Ollama withholds an answer, says that one failed, or gives more than one.
    let never = [
        "asked",
        "asked-structured",
        "answered",
        "answered-structured",
        "generation-failed",
        "several",
        "withheld",
    ];
    assert_eq!(said, of_a_driver(&rows, InferenceProvider::Ollama, &never));
}
