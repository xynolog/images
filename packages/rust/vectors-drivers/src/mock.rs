//! An embedding provider that asks nobody, and answers a vector worked out
//! from the text.

use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider};

/// The vector `MockEmbeddingProvider` answers for `text`: `dimensions`
/// numbers, the same every time, and of length one.
///
/// A test states the vector it expects with this, and so without asking the
/// provider it is testing. The number at each place is worked out from the
/// place and from one code point of the text: the text's code points are
/// taken in turn, and from the first again when they run out. So no more of
/// a text is read than its first `dimensions` code points. Nothing is
/// claimed of what the vectors say: texts alike in meaning are no nearer
/// than any others.
///
/// An empty text is given the vector of a text whose every code point is 0.
/// A vector whose numbers are all 0 is answered as it is, since nothing of
/// length one can be made of it.
pub fn deterministic_vector(text: &str, dimensions: usize) -> Vec<f64> {
    let mut points: Vec<u32> = text.chars().map(u32::from).collect();
    if points.is_empty() {
        points.push(0);
    }
    let vector: Vec<f64> = (0..dimensions)
        .map(|place| (f64::from(points[place % points.len()]) + place as f64 * 0.1).sin() * 0.5)
        .collect();
    let norm = vector
        .iter()
        .map(|number| number * number)
        .sum::<f64>()
        .sqrt();
    if norm > 0.0 {
        vector.into_iter().map(|number| number / norm).collect()
    } else {
        vector
    }
}

/// Answers each text with `deterministic_vector` of it, `dimensions` wide,
/// and asks nobody. What a text is for changes nothing here.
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
        // A real provider waits on a request, so a caller that is dropped is dropped inside the call. This has
        // nothing to wait on, and gives the runtime one turn so that the same is true of it.
        tokio::task::yield_now().await;
        Ok(deterministic_vector(text, self.dimensions))
    }

    async fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        tokio::task::yield_now().await;
        Ok(texts
            .iter()
            .map(|text| deterministic_vector(text, self.dimensions))
            .collect())
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        Ok(self.dimensions)
    }
}
