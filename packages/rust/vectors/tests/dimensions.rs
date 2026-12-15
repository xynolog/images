//! Asking a provider that may not be ready how wide its vectors are: what
//! is asked again, how often, after which waits, and what is answered when
//! the attempts are spent. How many attempts is Protocol's
//! `specs/src/embedding/requests.json` (`startAgain`), read through the SDK.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;
use xynolog_vectors::embedding::{
    EmbeddingError, ProviderError, SliceRef, policy, resolve_dimensions,
};
use xynolog_vectors::store::Dimensions;

const MODEL: &str = "a-model";

fn failed(status: Option<u16>, reached: bool) -> EmbeddingError {
    EmbeddingError::Provider(ProviderError {
        provider: "ollama",
        status,
        reached,
        model: MODEL.into(),
        body: "what the provider said".into(),
        slice: Some(SliceRef {
            index: 0,
            start: 0,
            end: 1,
        }),
    })
}

/// A provider that answers its attempts as `answers` says, in turn, and
/// every attempt after with the last of them; and when each attempt was made.
fn playing(answers: Vec<Result<usize, EmbeddingError>>) -> (Dimensions, Arc<Mutex<Vec<Instant>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&asked);
    let dimensions: Dimensions = Arc::new(move || {
        let mut asked = kept.lock().expect("the attempts");
        asked.push(Instant::now());
        let answer = answers[(asked.len() - 1).min(answers.len() - 1)].clone();
        Box::pin(async move { answer })
    });
    (dimensions, asked)
}

fn attempts(asked: &Mutex<Vec<Instant>>) -> usize {
    asked.lock().expect("the attempts").len()
}

fn start_again() -> usize {
    usize::try_from(policy().start_again).expect("a number of attempts")
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_is_ready_is_asked_once() {
    let (dimensions, asked) = playing(vec![Ok(768)]);
    assert_eq!(resolve_dimensions(&dimensions).await, Ok(768));
    assert_eq!(attempts(&asked), 1);
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_answers_404_is_asked_again_until_its_model_is_there() {
    let (dimensions, asked) = playing(vec![
        Err(failed(Some(404), true)),
        Err(failed(Some(404), true)),
        Ok(768),
    ]);
    assert_eq!(resolve_dimensions(&dimensions).await, Ok(768));
    assert_eq!(attempts(&asked), 3);
}

#[tokio::test(start_paused = true)]
async fn the_attempts_are_spent_on_a_model_that_never_comes_and_the_failure_says_both_things_a_404_can_mean()
 {
    let (dimensions, asked) = playing(vec![Err(failed(Some(404), true))]);
    let unavailable = resolve_dimensions(&dimensions).await;
    let EmbeddingError::Provider(last) = failed(Some(404), true) else {
        unreachable!("`failed` makes a provider's failure");
    };
    let attempts_made = policy().start_again;
    assert_eq!(
        unavailable,
        Err(EmbeddingError::ModelUnavailable {
            attempts: attempts_made,
            last
        })
    );
    assert_eq!(attempts(&asked), start_again());
    assert_eq!(
        unavailable.expect_err("unavailable").to_string(),
        format!(
            "Embedding model '{MODEL}' is still unavailable on ollama after {attempts_made} attempts. Either it has \
             not been fetched yet, or the configured model name is wrong: the provider answers 404 for both."
        )
    );
}

#[tokio::test(start_paused = true)]
async fn any_other_refusal_is_answered_at_once_as_it_is() {
    // A key that was refused is not accepted for waiting.
    let (dimensions, asked) = playing(vec![Err(failed(Some(401), true))]);
    assert_eq!(
        resolve_dimensions(&dimensions).await,
        Err(failed(Some(401), true))
    );
    assert_eq!(attempts(&asked), 1);
}

#[tokio::test(start_paused = true)]
async fn a_failure_that_is_no_providers_is_answered_at_once() {
    let unready = EmbeddingError::Setup("no client".into());
    let (dimensions, asked) = playing(vec![Err(unready.clone())]);
    assert_eq!(resolve_dimensions(&dimensions).await, Err(unready));
    assert_eq!(attempts(&asked), 1);
}

#[tokio::test(start_paused = true)]
async fn a_request_that_reached_the_provider_and_was_not_answered_is_not_asked_again() {
    // That is also a request that ran out of its time: it reached the provider.
    let (dimensions, asked) = playing(vec![Err(failed(None, true))]);
    assert_eq!(
        resolve_dimensions(&dimensions).await,
        Err(failed(None, true))
    );
    assert_eq!(attempts(&asked), 1);
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_is_not_listening_yet_is_asked_again_and_answers_once_it_listens() {
    let (dimensions, asked) = playing(vec![
        Err(failed(None, false)),
        Err(failed(None, false)),
        Ok(768),
    ]);
    assert_eq!(resolve_dimensions(&dimensions).await, Ok(768));
    assert_eq!(attempts(&asked), 3);
}

#[tokio::test(start_paused = true)]
async fn the_attempts_are_spent_on_a_provider_that_never_listens_and_the_failure_says_it_was_not_reached()
 {
    let (dimensions, asked) = playing(vec![Err(failed(None, false))]);
    assert_eq!(
        resolve_dimensions(&dimensions).await,
        Err(failed(None, false))
    );
    assert_eq!(attempts(&asked), start_again());
}

#[tokio::test(start_paused = true)]
async fn the_waits_between_the_attempts_double_from_a_second_to_at_most_fifteen_each_at_least_half_its_most()
 {
    let (dimensions, asked) = playing(vec![Err(failed(Some(404), true))]);
    let _ = resolve_dimensions(&dimensions).await;
    let asked = asked.lock().expect("the attempts").clone();
    let mut most = Duration::from_secs(1);
    for (attempt, pair) in asked.windows(2).enumerate() {
        let waited = pair[1] - pair[0];
        assert!(
            waited >= most / 2 && waited <= most,
            "wait {attempt}: {waited:?}, of at most {most:?}"
        );
        most = (most * 2).min(Duration::from_secs(15));
    }
}
