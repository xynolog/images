//! The embedding provider Ollama, asked over its HTTP API.

use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider};

/// An embedding model served by Ollama.
pub struct OllamaEmbeddingProvider {
    client: reqwest::Client,
}

impl OllamaEmbeddingProvider {
    pub fn new(model: &str, base_url: &str) -> Result<Self, EmbeddingError> {
        todo!("{model} {base_url}")
    }
}

impl EmbeddingProvider for OllamaEmbeddingProvider {
    async fn embed_query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        todo!("{text} {:?}", self.client)
    }

    async fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        todo!("{texts:?}")
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        todo!()
    }
}
