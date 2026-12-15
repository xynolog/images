//! How long a service asks the Archivist over the bus while nothing answers
//! there yet.
//!
//! A service that signs in before the Archivist has subscribed asks a
//! channel nobody answers yet, and the gateway says so
//! (`bus.peer-unavailable`). The Archivist's own start can take minutes, so
//! such a request is asked again, and any other failure is not.

use std::future::Future;
use tokio_util::sync::CancellationToken;
use xynolog::errors::{BusRequestErrorCode, RequestFailure};
use xynolog::retry::retry_with_backoff;
use xynolog::types::RetryBudget;

/// How long a request is asked again while the Archivist is not there to
/// answer: about five and a half minutes in all.
pub(crate) const UNTIL_THE_ARCHIVIST_ANSWERS: RetryBudget = RetryBudget {
    attempts: 17,
    initial_delay_ms: 1_000,
    max_delay_ms: 30_000,
};

/// Whether `failure` is a request nobody answered yet: the one failure asked
/// again.
pub(crate) fn nobody_answers(failure: &RequestFailure) -> bool {
    matches!(failure, RequestFailure::Bus(failure) if failure.code == BusRequestErrorCode::PeerUnavailable)
}

/// What `attempt` is answered, asked again while nobody answers, and asked
/// no more once `stopping` is cancelled: an attempt under way then finishes,
/// and a wait in progress ends at once. The last failure is answered as it
/// was.
pub(crate) async fn asked<T, F>(
    stopping: &CancellationToken,
    attempt: impl FnMut() -> F,
) -> Result<T, RequestFailure>
where
    F: Future<Output = Result<T, RequestFailure>>,
{
    retry_with_backoff(
        &UNTIL_THE_ARCHIVIST_ANSWERS,
        None,
        attempt,
        nobody_answers,
        |_| None,
        stopping.cancelled(),
    )
    .await
}
