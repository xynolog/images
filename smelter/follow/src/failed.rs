//! Why the Smelter could not do what an event or a piece of work asked.

use std::fmt;

use xynolog_vectors::embedding::EmbeddingError;
use xynolog_vectors::store::StoreError;

/// Why the Smelter could not do what it set out to.
#[derive(Debug)]
pub enum Failed {
    /// The embedding provider gave no vectors.
    Embedding(EmbeddingError),
    /// The index did not do what it was asked.
    Store(StoreError),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failed::Embedding(failed) => failed.fmt(f),
            Failed::Store(failed) => failed.fmt(f),
        }
    }
}

impl std::error::Error for Failed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Failed::Embedding(failed) => Some(failed),
            Failed::Store(failed) => Some(failed),
        }
    }
}
