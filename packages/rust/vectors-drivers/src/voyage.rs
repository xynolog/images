//! The embedding provider Voyage, asked over its HTTP API.

use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider};

/// An embedding model served by Voyage.
pub struct VoyageEmbeddingProvider {
    client: reqwest::Client,
}

impl VoyageEmbeddingProvider {
    pub fn new(model: &str, endpoint: &str, api_key: &str) -> Result<Self, reqwest::Error> {
        todo!("{model} {endpoint} {api_key}")
    }
}

impl EmbeddingProvider for VoyageEmbeddingProvider {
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
