//! Why the Smelter could not do what an event, a piece of planned work or a
//! rebuild asked of it. Each is what failed, as it failed: a failure of the
//! embedding provider is read for what it says of the provider, and nothing
//! is read out of a message.

use std::fmt;

use xynolog::errors::{RequestFailure, TransportError};
use xynolog_service::archivist::AnnotationsUnread;
use xynolog_service::content::ContentUnread;
use xynolog_smelter_extraction::extraction::ExtractionFailed;
use xynolog_vectors::embedding::EmbeddingError;
use xynolog_vectors::store::StoreError;

use crate::anchored::StoreFailed;

/// Why the Smelter could not do what it set out to.
#[derive(Debug)]
pub enum Failed {
    /// The embedding provider gave no vectors.
    Embedding(EmbeddingError),
    /// The provider answered with another number of vectors than it was
    /// handed texts.
    Vectors { texts: usize, vectors: usize },
    /// The index did not do what it was asked.
    Store(StoreError),
    /// A resource's bytes could not be read.
    Content(ContentUnread),
    /// A resource's bytes are not text in the charset their type states.
    Undecoded(TransportError),
    /// A resource's annotations could not be read.
    Annotations(AnnotationsUnread),
    /// The Archivist did not answer a read of the record on the bus.
    Asked(RequestFailure),
    /// The anchored-text store did not keep or list what it was asked to.
    Anchored(StoreFailed),
    /// Deriving a PDF's text failed.
    Extraction(ExtractionFailed),
    /// An event of the knowledge base's own log, which a Smelter does not
    /// follow, was handed to it.
    NoResource,
    /// The lanes are closed: the Smelter is stopping.
    Stopping,
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failed::Embedding(failed) => failed.fmt(f),
            Failed::Vectors { texts, vectors } => write!(
                f,
                "the embedding provider answered {vectors} vectors for {texts} texts"
            ),
            Failed::Store(failed) => failed.fmt(f),
            Failed::Content(failed) => failed.fmt(f),
            Failed::Undecoded(failed) => failed.fmt(f),
            Failed::Annotations(failed) => failed.fmt(f),
            Failed::Asked(failed) => failed.fmt(f),
            Failed::Anchored(failed) => failed.fmt(f),
            Failed::Extraction(failed) => failed.fmt(f),
            Failed::NoResource => f.write_str(
                "an event of the knowledge base's own log was handed to a Smelter, which follows the resources' logs alone",
            ),
            Failed::Stopping => f.write_str("the Smelter is stopping"),
        }
    }
}

impl std::error::Error for Failed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Failed::Embedding(failed) => Some(failed),
            Failed::Store(failed) => Some(failed),
            Failed::Content(failed) => Some(failed),
            Failed::Undecoded(failed) => Some(failed),
            Failed::Annotations(failed) => Some(failed),
            Failed::Asked(failed) => Some(failed),
            Failed::Anchored(failed) => Some(failed),
            Failed::Extraction(failed) => Some(failed),
            Failed::Vectors { .. } | Failed::NoResource | Failed::Stopping => None,
        }
    }
}

impl From<EmbeddingError> for Failed {
    fn from(failed: EmbeddingError) -> Failed {
        Failed::Embedding(failed)
    }
}

impl From<StoreError> for Failed {
    fn from(failed: StoreError) -> Failed {
        Failed::Store(failed)
    }
}

impl From<ContentUnread> for Failed {
    fn from(failed: ContentUnread) -> Failed {
        Failed::Content(failed)
    }
}

impl From<AnnotationsUnread> for Failed {
    fn from(failed: AnnotationsUnread) -> Failed {
        Failed::Annotations(failed)
    }
}

impl From<RequestFailure> for Failed {
    fn from(failed: RequestFailure) -> Failed {
        Failed::Asked(failed)
    }
}

impl From<StoreFailed> for Failed {
    fn from(failed: StoreFailed) -> Failed {
        Failed::Anchored(failed)
    }
}

impl From<ExtractionFailed> for Failed {
    fn from(failed: ExtractionFailed) -> Failed {
        Failed::Extraction(failed)
    }
}
