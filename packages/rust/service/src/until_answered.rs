//! How long a service asks the Archivist over the bus while nothing answers
//! there yet.
//!
//! A service that signs in before the Archivist has subscribed asks a
//! channel nobody answers yet, and the gateway says so
//! (`bus.peer-unavailable`). The Archivist's own start can take minutes, so
//! such a request is asked again, and any other failure is not.

use std::future::Future;
use std::pin::pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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
    mut attempt: impl FnMut() -> F,
) -> Result<T, RequestFailure>
where
    F: Future<Output = Result<T, RequestFailure>>,
{
    let attempting = &AtomicBool::new(false);
    let waited_after: Mutex<Option<RequestFailure>> = Mutex::new(None);
    let mut retrying = pin!(retry_with_backoff(
        &UNTIL_THE_ARCHIVIST_ANSWERS,
        None,
        || {
            attempting.store(true, Ordering::SeqCst);
            let answered = attempt();
            async move {
                let answered = answered.await;
                attempting.store(false, Ordering::SeqCst);
                answered
            }
        },
        |failure| {
            let again = nobody_answers(failure) && !stopping.is_cancelled();
            if again {
                *waited_after.lock().expect("the last failure") = Some(failure.clone());
            }
            again
        },
        |_| None,
    ));
    tokio::select! {
        biased;
        answered = &mut retrying => answered,
        () = stopping.cancelled() => {
            if attempting.load(Ordering::SeqCst) {
                retrying.await
            } else {
                Err(waited_after
                    .lock()
                    .expect("the last failure")
                    .take()
                    .expect("a wait follows a failure"))
            }
        }
    }
}
