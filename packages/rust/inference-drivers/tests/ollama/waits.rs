//! How long a generation lasts: as long as its caller waits, and no longer.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use xynolog_inference::client::InferenceClient;

use crate::played::{Answer, GENERATE, Ollama, generated};
use crate::{element, llama3, pass, settle, soon};

#[tokio::test]
async fn cancelling_a_generation_closes_its_connection() {
    for structured in [false, true] {
        let ollama = Ollama::scripted([Answer::Held]).await;
        let client = Arc::new(llama3(&ollama));
        let generating = tokio::spawn(async move {
            if structured {
                let element = element();
                let array = client.generate_structured("p", 100, 0.0, &element);
                array.await.map(drop)
            } else {
                client.generate_text("p", 100, 0.0).await.map(drop)
            }
        });
        ollama.arrived(GENERATE, 1).await;
        settle().await;
        assert!(!generating.is_finished());
        assert!(!ollama.was_left());

        generating.abort();
        let ended = soon(generating).await.expect_err("it was cancelled");
        assert!(ended.is_cancelled(), "{ended}");
        // The provider sees the request torn down: nothing goes on being generated for a caller that left.
        ollama.left().await;
        assert_eq!(ollama.generations().len(), 1);
    }
}

#[tokio::test]
async fn a_generation_waits_as_long_as_its_caller_does() {
    // Ollama sends nothing, not a header, until the whole answer is made. Any bound of the driver's would be a
    // ceiling on a generation's length that its caller never chose.
    let ollama = Ollama::scripted([Answer::Held]).await;
    let client = llama3(&ollama);
    let generating = tokio::spawn(async move { client.generate_text("p", 100, 0.0).await });
    ollama.arrived(GENERATE, 1).await;
    pass(36, Duration::from_secs(600)).await;
    assert!(!generating.is_finished());
    ollama.release(generated("at last", &json!({})));
    let answer = soon(generating).await.expect("the generation");
    assert_eq!(answer.expect("a text").text, "at last");
}
