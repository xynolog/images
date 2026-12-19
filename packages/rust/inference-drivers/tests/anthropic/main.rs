//! The Anthropic driver, against an Anthropic API these tests play over
//! HTTP (`test_anthropic.py`, `test_anthropic_structured.py`).
//!
//! The driver sends real requests to the stand-in, which answers the Models
//! API and each generation, whole or as a stream. What arrives is held
//! exactly, and so is what the driver makes of each answer: by the rules of
//! Protocol's WORKER-SERVICE.md (M5, D20, Y9, F3, F4, F10 to F14, T3), its
//! `worker/prompt-cases`, and its words, through the SDK's texts.
//!
//! No test reaches a provider or holds a key of one.

#![cfg(feature = "anthropic")]

mod answers;
mod api;
mod cancelled;
mod counted;
mod limits;
mod made;
mod refused;
mod requests;
mod waits;

use std::error::Error;
use std::future::Future;
use std::pin::pin;
use std::time::Duration;

use xynolog::service_texts::{
    worker_messages_errors_anthropic_refused, worker_messages_errors_wait_stated,
    worker_messages_said_anthropic, worker_messages_waits_milliseconds,
    worker_messages_waits_seconds,
};
use xynolog_inference::client::{InferenceClient, InferenceResponse, StructuredResponse};
use xynolog_inference::error::{InferenceError, ProviderStatusError, ProviderUnansweredError};
use xynolog_inference_drivers::anthropic::AnthropicInferenceClient;

use api::{Anthropic, element};

const MODEL: &str = "claude-x";
/// No key of any provider's.
const PLAYED_KEY: &str = "played";

/// The driver of `MODEL`, asking the stand-in.
fn driver(played: &Anthropic) -> AnthropicInferenceClient {
    AnthropicInferenceClient::new(MODEL, &played.origin, PLAYED_KEY).expect("a client is made")
}

/// The tokens a generation that is answered whole asks for here, and the
/// tokens of one that is streamed.
const WHOLE: u64 = 100;
const STREAMED: u64 = 64_000;

async fn text(
    client: &AnthropicInferenceClient,
    max_tokens: u64,
) -> Result<InferenceResponse, InferenceError> {
    client.generate_text("p", max_tokens, 0.0).await
}

async fn structured(
    client: &AnthropicInferenceClient,
    max_tokens: u64,
) -> Result<StructuredResponse, InferenceError> {
    client
        .generate_structured("p", max_tokens, 0.0, &element())
        .await
}

/// The failure of a generation of text and of a structured one, each asked
/// for `max_tokens`.
async fn both_failures(
    client: &AnthropicInferenceClient,
    max_tokens: u64,
) -> [(&'static str, InferenceError); 2] {
    let text = text(client, max_tokens).await;
    let structured = structured(client, max_tokens).await;
    [
        ("text", text.expect_err("no text")),
        ("structured", structured.expect_err("no array")),
    ]
}

/// A step of `hurried`'s clock, where what is waited is minutes.
const LONG: Duration = Duration::from_millis(250);
/// A step of it, where what is waited is about a second.
const SHORT: Duration = Duration::from_millis(25);

/// `asked`, on a clock moved by hand a `step` at a time while what it waits
/// for of the stand-in comes in its own time.
///
/// A paused clock runs ahead to the next timer whenever every task waits,
/// and a task that waits on a socket is one: the driver's bounds on a
/// request would end it. It stands still while a thread is asked to work.
///
/// A moment the machine is busy is many steps here, so a wait is held from
/// below, and from above by no less than 120 steps. A machine that stops
/// for a while stops this clock too.
async fn hurried<T>(step: Duration, asked: impl Future<Output = T>) -> T {
    let mut asked = pin!(asked);
    loop {
        let settled = tokio::task::spawn_blocking(|| {
            std::thread::sleep(Duration::from_millis(2));
        });
        tokio::select! {
            biased;
            answer = &mut asked => return answer,
            settled = settled => settled.expect("a thread that slept"),
        }
        tokio::time::advance(step).await;
    }
}

/// `asked`, on a paused clock that stands still: it ends only where it
/// waits for nothing but the stand-in.
async fn at_once<T>(asked: impl Future<Output = T>) -> T {
    let (ended, asking) = std::sync::mpsc::channel::<()>();
    let standing = tokio::task::spawn_blocking(move || {
        // Until `ended` is dropped, or it has waited so long that it waits for the clock.
        let _ = asking.recv_timeout(Duration::from_secs(60));
    });
    tokio::select! {
        answer = asked => {
            drop(ended);
            answer
        }
        _ = standing => panic!("it waits on a clock that stands still"),
    }
}

/// `asked`, which is not to take long: a minute, so that a machine that
/// stops for a while fails no test.
async fn soon<T>(asked: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(60), asked)
        .await
        .expect("an end within a minute")
}

/// What `anthropic-refused` says of a refusal of `status` that says
/// `message`.
fn refusal(status: u16, message: &str) -> String {
    worker_messages_errors_anthropic_refused(&worker_messages_said_anthropic(
        &status.to_string(),
        message,
    ))
}

/// What a failure says of the refusal `refusal`, whose header `header`
/// stated a wait of `stated` that is not waited.
fn not_waited(refusal: &str, header: &str, stated: &str) -> String {
    let said = match header {
        "retry-after-ms" => worker_messages_waits_milliseconds(stated),
        "retry-after" => worker_messages_waits_seconds(stated),
        other => panic!("{other} states no wait"),
    };
    worker_messages_errors_wait_stated(refusal, &said)
}

/// `failure`, which is a refusal with a status.
fn refused_with(failure: InferenceError) -> ProviderStatusError {
    match failure {
        InferenceError::ProviderStatus(refused) => refused,
        other => panic!("no refusal with a status: {other:?}"),
    }
}

/// `failure`, which no status refused, and which keeps what ended it.
fn unanswered(failure: InferenceError) -> ProviderUnansweredError {
    match failure {
        InferenceError::ProviderUnanswered(unanswered) => {
            let cause = unanswered.source().expect("what ended it");
            assert!(!cause.to_string().is_empty());
            unanswered
        }
        other => panic!("a failure that is none of a request left unanswered: {other:?}"),
    }
}
