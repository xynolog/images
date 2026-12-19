//! The Ollama driver, against an Ollama these tests play over HTTP
//! (`test_ollama.py`): a model's limits (`limits`), what a generation sends
//! (`requests`) and how its answer is read (`answers`), how long a call lasts
//! and what ends it (`waits`), what is logged (`logged`) and counted
//! (`counted`), and the client the factory makes (`made`).
//!
//! Protocol's tables are run where they state it: `worker/prompt-cases` for
//! the requests, the `ollama-*` lines of `worker/messages`, and the
//! `xynolog.inference.*` rows of `service-telemetry/telemetry`.

#![cfg(feature = "ollama")]

mod answers;
mod counted;
mod limits;
mod logged;
mod made;
mod played;
mod requests;
mod waits;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};
use xynolog_inference_drivers::ollama::OllamaInferenceClient;

use played::Ollama;

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// The driver of the model `llama3`, served by `ollama`.
fn llama3(ollama: &Ollama) -> OllamaInferenceClient {
    OllamaInferenceClient::new("llama3", &ollama.origin).expect("a client")
}

/// A caller's schema of one element.
fn element() -> Map<String, Value> {
    let element = json!({
        "type": "object",
        "properties": {"exact": {"type": "string"}},
        "required": ["exact"],
        "additionalProperties": false,
    });
    element.as_object().expect("an object's schema").clone()
}

/// Fail a test that waits on what never comes, rather than hang it.
async fn soon<T>(waited: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(60), waited)
        .await
        .expect("what was waited for came")
}

/// Long enough, in real time, for what is on a socket of this machine to be
/// read.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(30)).await;
}

/// Move the clock ahead, `steps` times by `step`, with a moment of real time
/// after each for what came due to run and to be read.
async fn pass(steps: u32, step: Duration) {
    tokio::time::pause();
    for _ in 0..steps {
        tokio::time::advance(step).await;
        // A blocking task in flight keeps a paused clock from moving by itself.
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(2)))
            .await
            .expect("a moment passes");
    }
    tokio::time::resume();
}
