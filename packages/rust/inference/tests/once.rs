//! What a driver learns once for every caller, as Python's drivers hold it
//! of their limits (`test_ollama.py`, `test_anthropic.py`): learned at the
//! first call and kept; shared by the callers that ask while it is being
//! learned; not ended by a caller that leaves; and not kept when it fails.

use std::error::Error;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tokio::sync::Semaphore;
use xynolog_inference::error::{InferenceError, ProviderStatusError, ProviderUnansweredError};
use xynolog_inference::once::Once;

/// A provider a test plays, asked for a model's window.
struct Played {
    asked: AtomicUsize,
    released: Semaphore,
    /// Whether an asking was ended before it was answered.
    ended_unanswered: AtomicBool,
}

impl Played {
    /// A provider that answers only once it is released.
    fn holding() -> Arc<Played> {
        Arc::new(Played {
            asked: AtomicUsize::new(0),
            released: Semaphore::new(0),
            ended_unanswered: AtomicBool::new(false),
        })
    }

    /// A provider that answers at once.
    fn answering() -> Arc<Played> {
        let played = Played::holding();
        played.released.add_permits(Semaphore::MAX_PERMITS);
        played
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// The asking, answered with `answer` once the provider is released.
    fn asking(
        self: &Arc<Played>,
        answer: Result<u64, InferenceError>,
    ) -> impl FnOnce() -> std::pin::Pin<Box<dyn Future<Output = Result<u64, InferenceError>> + Send>>
    + use<> {
        let played = self.clone();
        move || {
            Box::pin(async move {
                played.asked.fetch_add(1, Ordering::SeqCst);
                let mut asking = Asking {
                    played: played.clone(),
                    answered: false,
                };
                played
                    .released
                    .acquire()
                    .await
                    .expect("the played provider is never closed")
                    .forget();
                asking.answered = true;
                answer
            })
        }
    }
}

/// An asking under way: dropped before it is answered, it says so.
struct Asking {
    played: Arc<Played>,
    answered: bool,
}

impl Drop for Asking {
    fn drop(&mut self) {
        if !self.answered {
            self.played.ended_unanswered.store(true, Ordering::SeqCst);
        }
    }
}

fn refused() -> InferenceError {
    ProviderStatusError::new("the model is loading".to_owned(), 500).into()
}

fn unanswered() -> InferenceError {
    ProviderUnansweredError::new(
        "the window was asked for".to_owned(),
        io::Error::from(io::ErrorKind::ConnectionReset),
    )
    .into()
}

/// What a call ended with: the window learned, or the failure's words.
fn said(learned: Result<u64, InferenceError>) -> Result<u64, String> {
    learned.map_err(|failure| failure.to_string())
}

/// What ended the asking a call's failure came from, where a connection did.
fn ended_by(learned: Result<u64, InferenceError>) -> Option<io::ErrorKind> {
    let failure = learned.err()?;
    failure
        .source()?
        .downcast_ref::<io::Error>()
        .map(io::Error::kind)
}

async fn turns() {
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
}

async fn until(holds: impl Fn() -> bool) {
    for _ in 0..1_000 {
        if holds() {
            return;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn what_is_learned_at_the_first_call_is_kept() {
    let played = Played::answering();
    let once = Once::default();
    assert_eq!(said(once.get(played.asking(Ok(8192))).await), Ok(8192));
    assert_eq!(said(once.get(played.asking(Ok(4096))).await), Ok(8192));
    assert_eq!(played.asked(), 1);
}

#[tokio::test]
async fn callers_that_ask_at_once_share_one_asking() {
    let played = Played::holding();
    let once = Arc::new(Once::default());
    let first = tokio::spawn({
        let (once, asking) = (once.clone(), played.asking(Ok(4096)));
        async move { once.get(asking).await }
    });
    let second = tokio::spawn({
        let (once, asking) = (once.clone(), played.asking(Ok(4096)));
        async move { once.get(asking).await }
    });
    until(|| played.asked() == 1).await;
    turns().await;
    assert_eq!(played.asked(), 1);

    played.released.add_permits(1);
    assert_eq!(said(first.await.expect("the first caller ends")), Ok(4096));
    assert_eq!(
        said(second.await.expect("the second caller ends")),
        Ok(4096)
    );
    assert_eq!(played.asked(), 1);
}

#[tokio::test]
async fn a_caller_dropped_while_it_waits_leaves_at_once_and_the_others_still_get_it() {
    let played = Played::holding();
    let once = Arc::new(Once::default());
    // The caller that leaves is the one whose call began the asking.
    let leaving = tokio::spawn({
        let (once, asking) = (once.clone(), played.asking(Ok(4096)));
        async move { once.get(asking).await }
    });
    until(|| played.asked() == 1).await;
    let staying = tokio::spawn({
        let (once, asking) = (once.clone(), played.asking(Ok(4096)));
        async move { once.get(asking).await }
    });
    turns().await;

    leaving.abort();
    let left = leaving
        .await
        .expect_err("a caller dropped does not end on its own");
    assert!(left.is_cancelled(), "{left}");
    // What is learned once for every caller is not one caller's to end: the asking is still open.
    turns().await;
    assert!(!played.ended_unanswered.load(Ordering::SeqCst));

    played.released.add_permits(1);
    assert_eq!(
        said(staying.await.expect("the caller that stayed ends")),
        Ok(4096)
    );
    assert_eq!(played.asked(), 1);
}

#[tokio::test]
async fn an_asking_whose_every_caller_left_is_kept_for_the_next_call() {
    let played = Played::holding();
    let once = Arc::new(Once::default());
    let leaving = tokio::spawn({
        let (once, asking) = (once.clone(), played.asking(Ok(4096)));
        async move { once.get(asking).await }
    });
    until(|| played.asked() == 1).await;
    leaving.abort();
    assert!(leaving.await.is_err_and(|left| left.is_cancelled()));

    played.released.add_permits(1);
    turns().await;
    assert_eq!(said(once.get(played.asking(Ok(8192))).await), Ok(4096));
    assert_eq!(played.asked(), 1);
}

#[tokio::test]
async fn a_failure_is_not_kept_and_the_next_call_asks_again() {
    let played = Played::answering();
    let once = Once::default();
    assert_eq!(
        said(once.get(played.asking(Err(refused()))).await),
        Err(refused().to_string())
    );

    // The provider recovers, and the next call asks again.
    assert_eq!(said(once.get(played.asking(Ok(8192))).await), Ok(8192));
    assert_eq!(played.asked(), 2);
}

#[tokio::test]
async fn callers_that_share_an_asking_that_fails_share_its_failure() {
    let played = Played::holding();
    let once = Arc::new(Once::default());
    let first = tokio::spawn({
        let (once, asking) = (once.clone(), played.asking(Err(unanswered())));
        async move { once.get(asking).await }
    });
    until(|| played.asked() == 1).await;
    let second = tokio::spawn({
        let (once, asking) = (once.clone(), played.asking(Ok(4096)));
        async move { once.get(asking).await }
    });
    turns().await;

    played.released.add_permits(1);
    // Each caller has the failure whole: its words, and what ended the asking.
    let (first, second) = (
        first.await.expect("the first caller ends"),
        second.await.expect("the second caller ends"),
    );
    assert_eq!(said(first.clone()), Err(unanswered().to_string()));
    assert_eq!(said(second.clone()), Err(unanswered().to_string()));
    assert_eq!(ended_by(first), Some(io::ErrorKind::ConnectionReset));
    assert_eq!(ended_by(second), Some(io::ErrorKind::ConnectionReset));
    assert_eq!(played.asked(), 1);
}
