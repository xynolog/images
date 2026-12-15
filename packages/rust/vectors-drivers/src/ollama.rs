//! The embedding provider Ollama, asked over its HTTP API: one call,
//! `/api/embed`, of the model and the texts.

use std::sync::Arc;

use reqwest::Client;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider, ProviderError, TextKind};

use crate::requests::{Asking, Post, answered, client};

/// The embedding model `model`, served by the Ollama at `base_url`.
pub struct OllamaEmbeddingProvider {
    asking: Arc<Asking<Ollama>>,
}

impl OllamaEmbeddingProvider {
    pub fn new(model: &str, base_url: &str) -> Result<Self, EmbeddingError> {
        let ollama = Ollama {
            client: client(HeaderMap::new())?,
            url: format!("{}/api/embed", base_url.trim_end_matches('/')),
            model: model.to_owned(),
        };
        Ok(OllamaEmbeddingProvider {
            asking: Asking::new(ollama),
        })
    }
}

impl EmbeddingProvider for OllamaEmbeddingProvider {
    async fn embed_query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        self.asking.embed_query(text).await
    }

    async fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        self.asking.embed(texts, TextKind::Document).await
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        self.asking.dimensions().await
    }
}

struct Ollama {
    client: Client,
    url: String,
    model: String,
}

impl Post for Ollama {
    fn provider(&self) -> &'static str {
        "ollama"
    }

    fn model(&self) -> &str {
        &self.model
    }

    async fn post(
        &self,
        texts: &[String],
        _kind: TextKind,
    ) -> Result<Vec<Vec<f64>>, ProviderError> {
        // Nothing of what the texts are for is sent: Ollama's call has no member that says it.
        let request = self
            .client
            .post(&self.url)
            .json(&json!({"model": self.model, "input": texts}));
        answered(self, request, |answer| vectors(answer, texts.len())).await
    }
}

/// The vectors an answer holds: one for each of `texts` texts, in their
/// order. Says what is wrong with an answer that does not hold them.
fn vectors(answer: &[u8], texts: usize) -> Result<Vec<Vec<f64>>, String> {
    let unread =
        || "the answer is not an object whose `embeddings` is a list of vectors".to_owned();
    let answer: Value = serde_json::from_slice(answer).map_err(|_| unread())?;
    let vectors: Vec<Vec<f64>> = answer
        .as_object()
        .and_then(|answer| answer.get("embeddings"))
        .and_then(|listed| serde_json::from_value(listed.clone()).ok())
        .ok_or_else(unread)?;
    if vectors.len() != texts {
        return Err(format!(
            "the answer's vectors number {}, and the texts sent {texts}",
            vectors.len()
        ));
    }
    if vectors.iter().any(Vec::is_empty) {
        return Err("the answer holds a vector of no numbers".to_owned());
    }
    Ok(vectors)
}
