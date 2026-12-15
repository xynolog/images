//! An embedding provider that asks nobody, and answers a vector worked out
//! from the text.

use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider};

/// The vector the mock answers for `text`, `dimensions` wide.
pub fn deterministic_vector(text: &str, dimensions: usize) -> Vec<f64> {
    todo!("{text} {dimensions}")
}

/// A provider of vectors `dimensions` wide, each `deterministic_vector`'s.
#[derive(Debug, Clone)]
pub struct MockEmbeddingProvider {
    dimensions: usize,
}

impl MockEmbeddingProvider {
    pub fn new(dimensions: usize) -> Self {
        Self { dimensions }
    }
}

impl EmbeddingProvider for MockEmbeddingProvider {
    async fn embed_query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        todo!("{text} {}", self.dimensions)
    }

    async fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        todo!("{texts:?}")
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        todo!()
    }
}
