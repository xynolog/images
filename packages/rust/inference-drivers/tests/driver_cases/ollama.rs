//! The cases of a provider's every generation, played on an Ollama. When a
//! request is asked again is so of every provider but this one, whose
//! driver asks each once.

#[allow(dead_code)]
#[path = "../ollama/played.rs"]
mod played;

use serde_json::{Map, json};
use xynolog::protocol_data::InferenceDriverCasesCountedItem;
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::ollama::OllamaInferenceClient;

use crate::counted_model;
use played::{Answer, Ollama, generated, refused};

/// How the generation of `case` ended.
pub async fn counted(case: &InferenceDriverCasesCountedItem) -> Result<(), InferenceError> {
    let said = |text: &str| generated(text, &json!({}));
    let answer = match (case.fails.as_deref(), case.detail.as_deref()) {
        (None, None) => said(if case.structured { "[]" } else { "ok" }),
        (Some("unreadable"), Some("empty")) => said(""),
        (Some("unreadable"), Some("not-an-object")) => {
            Answer::Said(axum::http::StatusCode::OK, "<html>".to_owned())
        }
        (Some("unreadable"), Some("not-json")) => said("I found three."),
        (Some("unreadable"), Some("not-array")) => said("{}"),
        (Some("refused"), None) => refused(503, "busy"),
        (Some("generation-unanswered"), None) => Answer::HungUp,
        other => panic!(
            "{}: no Ollama is played that ends it so: {other:?}",
            case.name
        ),
    };
    let ollama = Ollama::scripted([answer]).await;
    let client = OllamaInferenceClient::new(&counted_model(&case.name), &ollama.origin)
        .expect("a client is made");
    if case.structured {
        let element = Map::new();
        let array = client.generate_structured("p", 100, 0.0, &element);
        array.await.map(drop)
    } else {
        client.generate_text("p", 100, 0.0).await.map(drop)
    }
}
