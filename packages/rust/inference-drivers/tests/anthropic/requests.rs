//! The request a generation is (D20, Y9), each one Protocol's
//! `worker/prompt-cases` states of an Anthropic engine among them.

use std::path::Path;

use opentelemetry::global;
use opentelemetry::trace::{
    FutureExt, SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState,
};
use opentelemetry_sdk::propagation::TraceContextPropagator;
use serde_json::{Map, Value, json};
use xynolog::protocol_data::{
    WorkerPromptCasesCasesItem, WorkerPromptCasesRequestsItem, worker_answer_formats,
    worker_prompt_cases,
};
use xynolog_inference::client::{InferenceClient, TokenUsage};

use crate::api::{Anthropic, model_info, reply};
use crate::stand_in::{element, saying};
use crate::{MODEL, PLAYED_KEY, driver};

/// The request for `max_tokens` of an answer to `prompt`, and nothing else.
fn said_to(prompt: &str, max_tokens: u64) -> Value {
    json!({
        "model": MODEL,
        "max_tokens": max_tokens,
        "messages": [{"role": "user", "content": prompt}],
    })
}

/// `request`, with `name` beside.
fn with(mut request: Value, name: &str, value: Value) -> Value {
    request[name] = value;
    request
}

/// What a request for an array of `element` adds.
fn array_of(element: &Map<String, Value>) -> Value {
    json!({
        "format": {"type": "json_schema", "schema": {"type": "array", "items": element}},
    })
}

#[tokio::test]
async fn text_is_one_request_of_exactly_these_members() {
    let played = Anthropic::stood_in().await;
    played.script([reply("hello world")]);
    let answer = driver(&played)
        .generate_text("p", 100, 0.0)
        .await
        .expect("text");
    assert_eq!(answer.text, "hello world");
    assert_eq!(answer.stop_reason, "end_turn");
    assert_eq!(
        answer.usage,
        Some(TokenUsage {
            input_tokens: 10,
            output_tokens: 5,
        })
    );
    // No tools, no schema, no temperature, and no `stream`: the answer is asked for whole.
    assert_eq!(played.generations(), [said_to("p", 100)]);
    let [asked] = &played.asked()[..] else {
        panic!("one request");
    };
    assert_eq!(asked.header("anthropic-version"), Some("2026-10-21"));
    assert_eq!(asked.header("content-type"), Some("application/json"));
    let carried = asked.header("authorization") == Some(&format!("Bearer {PLAYED_KEY}"));
    assert!(carried, "the key is not carried as a bearer token");
    assert!(!asked.headers.contains_key("x-api-key"));
}

#[tokio::test]
async fn an_array_is_asked_for_by_the_callers_schema_under_an_array_with_no_tool_and_no_assistant_turn()
 {
    let played = Anthropic::stood_in().await;
    played.script([reply(r#"[{"exact":"Paris"}]"#)]);
    let answer = driver(&played)
        .generate_structured("Extract locations", 1000, 0.0, &element())
        .await
        .expect("an array");
    assert_eq!(
        played.generations(),
        [with(
            said_to("Extract locations", 1000),
            "output_config",
            array_of(&element())
        )]
    );
    assert_eq!(answer.items, [json!({"exact": "Paris"})]);
    assert_eq!(answer.stop_reason, "end_turn");
}

#[tokio::test]
async fn the_temperature_a_caller_states_is_sent_on_neither_path() {
    // The stand-in refuses a generation that sends one, as the provider does.
    for temperature in [0.7, 0.0] {
        let played = Anthropic::stood_in().await;
        played.script([reply("ok"), reply("[]")]);
        let client = driver(&played);
        assert!(!client.sends_temperature());
        let text = client.generate_text("p", 100, temperature).await;
        assert_eq!(text.expect("text").text, "ok");
        let array = client
            .generate_structured("p", 100, temperature, &element())
            .await;
        assert_eq!(array.expect("an array").items, Vec::<Value>::new());
        assert_eq!(
            played.generations(),
            [
                said_to("p", 100),
                with(said_to("p", 100), "output_config", array_of(&element())),
            ]
        );
    }
}

#[tokio::test]
async fn an_answer_of_over_21333_tokens_is_asked_for_as_a_stream_and_read_the_same() {
    let said = r#"[{"exact":"A"},{"exact":"the “best” café"}]"#;
    let items = [json!({"exact": "A"}), json!({"exact": "the “best” café"})];
    let usage = Some(TokenUsage {
        input_tokens: 10,
        output_tokens: 5,
    });
    let played = Anthropic::stood_in().await;
    played.script([reply(said), reply(said), reply(said), reply(said)]);
    let client = driver(&played);
    for max_tokens in [21_333, 21_334] {
        let text = client
            .generate_text("p", max_tokens, 0.0)
            .await
            .expect("text");
        assert_eq!(text.text, said);
        assert_eq!(text.stop_reason, "end_turn");
        assert_eq!(text.usage, usage);
        let array = client
            .generate_structured("p", max_tokens, 0.0, &element())
            .await
            .expect("an array");
        assert_eq!(array.items, items);
        assert_eq!(array.stop_reason, "end_turn");
        assert_eq!(array.usage, usage);
    }
    let streamed = with(said_to("p", 21_334), "stream", json!(true));
    assert_eq!(
        played.generations(),
        [
            said_to("p", 21_333),
            with(said_to("p", 21_333), "output_config", array_of(&element())),
            streamed.clone(),
            with(streamed, "output_config", array_of(&element())),
        ]
    );
}

#[tokio::test]
async fn a_whole_answer_is_the_tokens_the_driver_states_of_an_hour_give_in_ten_minutes() {
    let played = Anthropic::stood_in().await;
    let limits = driver(&played).limits().await.expect("limits");
    assert_eq!(
        limits.output_tokens_per_hour.map(|hour| hour / 6),
        Some(21_333)
    );
}

#[tokio::test]
async fn every_request_protocol_states_of_an_anthropic_engine_is_sent_as_it_states_it() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let cases = worker_prompt_cases(&root).expect("the prompt cases").cases;
    let formats = worker_answer_formats(&root)
        .expect("the answer formats")
        .formats;
    let mut held = 0;
    for case in cases {
        let (name, asks, prompt, requests) = match case {
            WorkerPromptCasesCasesItem::Mark(mark) => {
                (mark.name, Some(mark.asks), mark.prompt, mark.requests)
            }
            WorkerPromptCasesCasesItem::Yield(generation) => (
                generation.name,
                None,
                generation.prompt,
                generation.requests,
            ),
        };
        let element = asks.map(|asks| {
            let format = formats
                .iter()
                .find(|format| format.name == asks)
                .unwrap_or_else(|| panic!("{name} asks for {asks}, which no format is"));
            let Value::Object(element) = format.element.clone() else {
                panic!("the element {asks} is no object");
            };
            element
        });
        for request in requests {
            let WorkerPromptCasesRequestsItem::Anthropic(stated) = request else {
                continue;
            };
            held += 1;
            let count = |tokens: i64| u64::try_from(tokens).expect("a count");
            let max_tokens = count(stated.max_tokens);
            let played = Anthropic::stood_in().await;
            played.set_model(saying(
                200,
                &model_info(
                    count(stated.max_input_tokens),
                    count(stated.max_output_tokens),
                ),
            ));
            played.script([reply("[]")]);
            let client = driver(&played);

            // The Worker sizes the request by what the driver learned of the model.
            let wire = client.limits().await.expect("limits").wire;
            assert_eq!(
                (wire.context_tokens, wire.max_output_tokens),
                (
                    count(stated.max_input_tokens),
                    count(stated.max_output_tokens)
                ),
                "{name}"
            );
            let mut expected = said_to(&prompt, max_tokens);
            if stated.stream {
                expected = with(expected, "stream", json!(true));
            }
            match &element {
                Some(element) => {
                    expected = with(expected, "output_config", array_of(element));
                    client
                        .generate_structured(&prompt, max_tokens, 0.0, element)
                        .await
                        .expect("an array");
                }
                None => {
                    client
                        .generate_text(&prompt, max_tokens, 0.0)
                        .await
                        .expect("text");
                }
            }
            assert_eq!(played.generations(), [expected], "{name}");
        }
    }
    assert!(held > 0, "no case states a request of an Anthropic engine");
}

#[tokio::test]
async fn no_request_carries_the_trace_it_was_made_in() {
    // What a service installs, so that its own requests carry one.
    global::set_text_map_propagator(TraceContextPropagator::new());
    let within = opentelemetry::Context::new().with_remote_span_context(SpanContext::new(
        TraceId::from(0x4BF9_2F35_77B3_4DA6_A3CE_929D_0E0E_4736),
        SpanId::from(0x00F0_67AA_0BA9_02B7),
        TraceFlags::SAMPLED,
        false,
        TraceState::default(),
    ));
    let played = Anthropic::stood_in().await;
    played.script([reply("[]")]);
    driver(&played)
        .generate_structured("p", 100, 0.0, &element())
        .with_context(within)
        .await
        .expect("an array");
    // The Models API's request and the generation's.
    let asked = played.asked();
    assert_eq!(asked.len(), 2);
    for asked in asked {
        assert!(!asked.headers.contains_key("traceparent"), "{}", asked.what);
    }
}
