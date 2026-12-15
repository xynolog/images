//! What an embedding provider is asked and answers, and the failure one
//! gives.
//!
//! A provider makes a vector of a text. Which model it asks, and where, is
//! given to it when it is made. Whoever asks says what the text is for, a
//! query or a document, since a provider may make another vector of the same
//! words for each. A vector is as wide as the model makes it: the width is
//! measured by asking the provider, and is written down nowhere.
//!
//! How a provider is asked for many texts, and how often a starting service
//! asks one that is not ready yet, are Protocol's table
//! (`specs/src/embedding/requests.json`), which the SDK embeds.

use std::fmt;
use std::future::Future;
use std::sync::LazyLock;

use xynolog::retry::retry_with_backoff;
use xynolog::service_tables;
use xynolog::types::{EmbeddingRequests, RetryBudget};

use crate::store::Dimensions;

/// How a service asks its embedding provider for vectors, as Protocol's
/// table states it.
pub fn policy() -> &'static EmbeddingRequests {
    static POLICY: LazyLock<EmbeddingRequests> = LazyLock::new(|| {
        service_tables::embedding_requests()
            .expect("the SDK embeds Protocol's embedding-requests table, which reads as its type")
    });
    &POLICY
}

/// What a text is for: a query is a text an index is searched by, and a
/// document a text that is put in one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    Query,
    Document,
}

impl TextKind {
    /// The word a provider that is told what a text is for is told.
    pub const fn as_str(self) -> &'static str {
        match self {
            TextKind::Query => "query",
            TextKind::Document => "document",
        }
    }
}

/// Which of a batch's texts one request carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SliceRef {
    /// Which request of the batch it was, counted from 0.
    pub index: usize,
    /// The first of its texts, counted from 0 in the batch.
    pub start: usize,
    /// One past the last of its texts.
    pub end: usize,
}

/// A request to an embedding provider that gave no vectors.
///
/// `status` is what the provider answered, and `None` where no answer came.
/// `reached` is `false` where no connection to the provider could be made at
/// all, which is how a provider that is still starting looks; a request that
/// was sent and ran out of time, or broke off, reached it. `body` is what
/// the provider answered, or, with no answer, what went wrong. `slice` says
/// which request of a batch it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    pub provider: &'static str,
    pub status: Option<u16>,
    pub reached: bool,
    pub model: String,
    pub body: String,
    pub slice: Option<SliceRef>,
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} embed error ", self.provider)?;
        match self.status {
            Some(status) => write!(f, "{status}")?,
            None => f.write_str("no response")?,
        }
        if let Some(slice) = self.slice {
            write!(
                f,
                " (slice {}, texts {} to {})",
                slice.index, slice.start, slice.end
            )?;
        }
        write!(f, ": {}", self.body)
    }
}

impl std::error::Error for ProviderError {}

/// What went wrong asking an embedding provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbeddingError {
    /// A request that gave no vectors.
    Provider(ProviderError),
    /// Asked as often as a starting service asks, the provider answered 404
    /// every time: its model is not fetched yet, or its name is wrong.
    ModelUnavailable { attempts: u64, last: ProviderError },
    /// The provider could not be made ready to ask: a key no request can
    /// carry, or no client to carry it.
    Setup(String),
}

impl fmt::Display for EmbeddingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EmbeddingError::Provider(failed) => failed.fmt(f),
            EmbeddingError::ModelUnavailable { attempts, last } => write!(
                f,
                "Embedding model '{}' is still unavailable on {} after {attempts} attempts. \
                 Either it has not been fetched yet, or the configured model name is wrong: \
                 the provider answers 404 for both.",
                last.model, last.provider
            ),
            EmbeddingError::Setup(said) => f.write_str(said),
        }
    }
}

impl std::error::Error for EmbeddingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EmbeddingError::Provider(_) | EmbeddingError::Setup(_) => None,
            EmbeddingError::ModelUnavailable { last, .. } => Some(last),
        }
    }
}

/// An embedding provider, as a service asks it.
pub trait EmbeddingProvider: Send + Sync {
    /// The vector of one text an index is searched by.
    fn embed_query(
        &self,
        text: &str,
    ) -> impl Future<Output = Result<Vec<f64>, EmbeddingError>> + Send;

    /// The vector of each text that is put in an index, in the order of the
    /// texts. One request that fails fails them all, and says which request
    /// it was.
    fn embed_documents(
        &self,
        texts: &[String],
    ) -> impl Future<Output = Result<Vec<Vec<f64>>, EmbeddingError>> + Send;

    /// How wide this provider's vectors are, measured by asking it for one,
    /// once. A measurement that failed is not kept: the next call measures
    /// again.
    fn dimensions(&self) -> impl Future<Output = Result<usize, EmbeddingError>> + Send;
}

/// How long the first wait of a start is, before the provider is asked again.
const FIRST_WAIT_MS: u64 = 1_000;
/// The longest a start waits between two attempts.
const LONGEST_WAIT_MS: u64 = 15_000;

/// The attempts and the waits of a start: the table's `startAgain` attempts,
/// with waits from `FIRST_WAIT_MS` up to `LONGEST_WAIT_MS`.
pub(crate) fn start_budget() -> RetryBudget {
    RetryBudget {
        attempts: policy().start_again,
        initial_delay_ms: FIRST_WAIT_MS,
        max_delay_ms: LONGEST_WAIT_MS,
    }
}

/// What `dimensions` answers, asked of a provider that may not be ready yet.
///
/// A provider is not ready when it answers 404, which is taken to mean its
/// model is still being fetched, and when no connection to it could be made,
/// which is taken to mean it is still starting. Either is asked again, as
/// many times in all as the table's `startAgain`, with waits of at most 1,
/// 2, 4 and 8 seconds and then 15, each at least half of its most. Any other
/// failure is answered at once, as it is.
///
/// Attempts spent on a provider that was not reached answer its failure as
/// it is. Attempts spent on a 404 answer `ModelUnavailable`, which names
/// both things a 404 can mean.
pub async fn resolve_dimensions(dimensions: &Dimensions) -> Result<usize, EmbeddingError> {
    let budget = start_budget();
    let answered = retry_with_backoff(
        &budget,
        None,
        || dimensions(),
        not_ready,
        |_| None,
        std::future::pending(),
    )
    .await;
    match answered {
        Err(EmbeddingError::Provider(last)) if last.status == Some(404) => {
            Err(EmbeddingError::ModelUnavailable {
                attempts: budget.attempts,
                last,
            })
        }
        answered => answered,
    }
}

/// Whether a failure is one that passes by itself: the model is on its way,
/// or the provider is still starting.
fn not_ready(failed: &EmbeddingError) -> bool {
    match failed {
        EmbeddingError::Provider(failed) => failed.status == Some(404) || !failed.reached,
        EmbeddingError::ModelUnavailable { .. } | EmbeddingError::Setup(_) => false,
    }
}
