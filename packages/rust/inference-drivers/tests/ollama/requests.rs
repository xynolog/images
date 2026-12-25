//! What a generation sends: one request of exactly D1's members, with the
//! window sized to what is sent (D3), and nothing where that is over the
//! model's own.

use std::collections::BTreeMap;
use std::error::Error;

use serde_json::{Value, json};
use xynolog::protocol_data::{
    WorkerPromptCasesCasesItem, WorkerPromptCasesOptions, WorkerPromptCasesRequestsItem,
    worker_answer_formats, worker_prompt_cases,
};
use xynolog::service_texts::worker_messages_errors_over_window;
use xynolog_inference::client::{InferenceClient, InferenceResponse, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::ollama::OllamaInferenceClient;

use crate::played::{GENERATE, Ollama, SHOW, generated, refused, window};
use crate::{element, llama3, protocol, settle};

/// The one generation `ollama` was asked for: its options, and all it states
/// beside them.
fn sent(ollama: &Ollama) -> (WorkerPromptCasesOptions, Value) {
    let generations = ollama.generations();
    let [generation] = &generations[..] else {
        panic!("one generation, not {generations:?}");
    };
    let mut beside = generation.clone();
    let options = beside["options"].take();
    let options = serde_json::from_value(options).expect("a generation's options, and no other");
    (options, beside)
}

/// What a generation of `llama3` states beside its options, for `prompt`.
fn beside(prompt: &str) -> Value {
    json!({"model": "llama3", "prompt": prompt, "stream": false, "think": false, "options": null})
}

/// The same, of a generation whose answer is an array of `element`s.
fn beside_structured(prompt: &str, element: &Value) -> Value {
    let mut beside = beside(prompt);
    beside["format"] = json!({"type": "array", "items": element});
    beside
}

fn options(num_predict: i64, num_ctx: i64, temperature: f64) -> WorkerPromptCasesOptions {
    WorkerPromptCasesOptions {
        num_predict,
        num_ctx,
        temperature,
    }
}

#[tokio::test]
async fn a_generation_is_one_post_of_exactly_these_members() {
    let ollama = Ollama::scripted([generated("hello", &json!({}))]).await;
    // Slashes at the end of the address are no part of it.
    let client =
        OllamaInferenceClient::new("llama3", &format!("{}//", ollama.origin)).expect("a client");
    assert_eq!(
        client.generate_text("p", 100, 0.3).await.expect("a text"),
        InferenceResponse {
            text: "hello".to_owned(),
            stop_reason: "end_turn".to_owned(),
            usage: None,
        }
    );
    // No `format`: a plain generation is held to no schema. One token of prompt, one for its slack, a hundred of
    // answer, and the template's allowance.
    assert_eq!(sent(&ollama), (options(100, 166, 0.3), beside("p")));
    let asked = ollama.asked();
    let whats: Vec<&str> = asked.iter().map(|asked| asked.what.as_str()).collect();
    assert_eq!(whats, [SHOW, GENERATE]);
    assert_eq!(asked[1].headers["content-type"], "application/json");
}

#[tokio::test]
async fn a_structured_generation_sends_the_callers_schema_as_the_elements_of_an_array() {
    let ollama = Ollama::scripted([generated(r#"[{"exact":"Paris"}]"#, &json!({}))]).await;
    let answer = llama3(&ollama)
        .generate_structured("p", 100, 0.0, &element())
        .await
        .expect("an array");
    assert_eq!(
        answer,
        StructuredResponse {
            items: vec![json!({"exact": "Paris"})],
            stop_reason: "end_turn".to_owned(),
            usage: None,
        }
    );
    assert_eq!(
        sent(&ollama),
        (
            options(100, 166, 0.0),
            beside_structured("p", &Value::Object(element()))
        )
    );
}

#[tokio::test]
async fn it_sends_what_each_prompt_case_holds_a_request_of_an_ollama_to() {
    let formats: BTreeMap<String, Value> = worker_answer_formats(&protocol())
        .expect("the answer formats")
        .formats
        .into_iter()
        .map(|format| (format.name, format.element))
        .collect();
    let mut ran = 0;
    for case in worker_prompt_cases(&protocol())
        .expect("the prompt cases")
        .cases
    {
        // A mark job's generation asks for an array of the element its format states, and a yield job's for a text.
        let (name, prompt, element, requests) = match case {
            WorkerPromptCasesCasesItem::Mark(mark) => {
                let element = formats[&mark.asks].clone();
                (mark.name, mark.prompt, Some(element), mark.requests)
            }
            WorkerPromptCasesCasesItem::Yield(job) => (job.name, job.prompt, None, job.requests),
        };
        for request in requests {
            let WorkerPromptCasesRequestsItem::Ollama(request) = request else {
                continue;
            };
            let context_length = u64::try_from(request.context_length).expect("a window");
            let num_predict = u64::try_from(request.options.num_predict).expect("a budget");
            let temperature = request.options.temperature;

            let ollama = Ollama::showing(window(context_length)).await;
            ollama.script([generated("[]", &json!({}))]);
            let client = llama3(&ollama);
            let expected = match &element {
                Some(element) => {
                    let schema = element.as_object().expect("an element's schema");
                    client
                        .generate_structured(&prompt, num_predict, temperature, schema)
                        .await
                        .unwrap_or_else(|failure| panic!("{name}: {failure}"));
                    beside_structured(&prompt, element)
                }
                None => {
                    client
                        .generate_text(&prompt, num_predict, temperature)
                        .await
                        .unwrap_or_else(|failure| panic!("{name}: {failure}"));
                    beside(&prompt)
                }
            };
            assert_eq!(sent(&ollama), (request.options, expected), "{name}");
            ran += 1;
        }
    }
    assert!(ran > 0, "no case states a request of an Ollama");
}

#[tokio::test]
async fn num_ctx_covers_the_prompt_and_the_answer_and_is_never_above_the_window() {
    for (what, prompt, max_tokens, num_ctx) in [
        // 1000 tokens of prompt and 500 of answer, a fifth of the prompt again, and 64 for the model's template.
        ("a round prompt", "x".repeat(4000), 500, 1764),
        // A token is four code points, rounded up: 4001 are 1001 tokens, and a fifth of that rounds up to 201.
        ("a prompt one over", "x".repeat(4001), 500, 1766),
        ("no prompt", String::new(), 500, 564),
        // Code points, not bytes: eight emoji are eight code points, two tokens.
        ("emoji", "\u{1f600}".repeat(8), 100, 167),
        // 6000 + 2000 + 1200 + 64 is over 8192.
        ("capped at the window", "x".repeat(24000), 2000, 8192),
        ("the window filled", "x".repeat(24768), 2000, 8192),
    ] {
        let ollama = Ollama::scripted([generated("ok", &json!({}))]).await;
        llama3(&ollama)
            .generate_text(&prompt, max_tokens, 0.0)
            .await
            .unwrap_or_else(|failure| panic!("{what}: {failure}"));
        let num_predict = i64::try_from(max_tokens).expect("a budget");
        assert_eq!(
            sent(&ollama).0,
            options(num_predict, num_ctx, 0.0),
            "{what}"
        );
    }
}

#[tokio::test]
async fn a_prompt_and_answer_over_the_window_are_refused_and_nothing_is_asked_of_the_model() {
    let ollama = Ollama::showing(window(2048)).await;
    let client = llama3(&ollama);
    // One token over is over.
    for (length, prompt_tokens) in [(40_000, "10000"), (6196, "1549")] {
        let prompt = "x".repeat(length);
        let words = worker_messages_errors_over_window(prompt_tokens, "500", "llama3", "2048");
        let text = client.generate_text(&prompt, 500, 0.3).await;
        let array = client
            .generate_structured(&prompt, 500, 0.3, &element())
            .await;
        for failure in [text.expect_err("a text"), array.expect_err("an array")] {
            assert!(
                matches!(failure, InferenceError::OverWindow(_)),
                "{failure:?}"
            );
            assert_eq!(failure.to_string(), words);
            assert!(failure.source().is_none());
        }
    }
    assert!(ollama.generations().is_empty());
}

#[tokio::test]
async fn the_temperature_is_always_sent() {
    let ollama = Ollama::scripted(["ok", "[]"].map(|text| generated(text, &json!({})))).await;
    let client = llama3(&ollama);
    let limits = client.limits().await.expect("its limits");
    assert_eq!(limits.wire.accepts_temperature, Some(true));
    assert!(client.sends_temperature());
    client.generate_text("p", 100, 0.3).await.expect("a text");
    client
        .generate_structured("p", 100, 0.9, &element())
        .await
        .expect("an array");
    let temperatures: Vec<Value> = ollama
        .generations()
        .iter()
        .map(|generation| generation["options"]["temperature"].clone())
        .collect();
    assert_eq!(temperatures, [json!(0.3), json!(0.9)]);
}

// No request is asked again, so one sent on a connection that had died unseen would fail its caller. Each has its own.

#[tokio::test]
async fn two_generations_in_turn_arrive_on_two_connections() {
    let ollama = Ollama::scripted(["one", "two"].map(|said| generated(said, &json!({})))).await;
    let client = llama3(&ollama);
    for said in ["one", "two"] {
        let answer = client.generate_text("p", 100, 0.0).await.expect("a text");
        assert_eq!(answer.text, said);
        // A connection that is kept is free again by the next generation.
        settle().await;
    }
    assert_eq!(ollama.connections(GENERATE), 2);
}

#[tokio::test]
async fn limits_asked_for_twice_in_turn_are_asked_for_on_two_connections() {
    let ollama = Ollama::showing(refused(503, "loading")).await;
    let client = llama3(&ollama);
    for _ in 0..2 {
        client.limits().await.expect_err("its limits are refused");
        settle().await;
    }
    assert_eq!(ollama.connections(SHOW), 2);
}
