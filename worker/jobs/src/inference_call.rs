//! The bound on one call to a model: no call waits forever.
//!
//! A call to a model is the one thing a job awaits that has no bound of its
//! own. Unbounded, a request that never settles would hold its engine for
//! good, since an engine that holds a job claims no other. The bound turns
//! that into an ordinary failure of the job, and ends the request: the call
//! is dropped, so its driver tears the request down, and no answer nobody
//! will use is paid for.

use std::fmt;
use std::pin::{Pin, pin};

use serde_json::{Map, Value};
use tokio::time::{Instant, interval_at, sleep_until};
use xynolog::timing::{INFERENCE_HEARTBEAT, INFERENCE_TIMEOUT};
use xynolog::types::KbDid;
use xynolog_inference::client::{InferenceClient, InferenceResponse, StructuredResponse};
use xynolog_inference::error::InferenceError;

use crate::failure::CallError;
use crate::said;
use crate::telemetry::{Generation, generating};

/// The bound ran out before the model answered. It says nothing about the
/// request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferenceTimeoutError {
    message: String,
}

impl InferenceTimeoutError {
    pub fn new(message: String) -> InferenceTimeoutError {
        InferenceTimeoutError { message }
    }
}

impl fmt::Display for InferenceTimeoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for InferenceTimeoutError {}

/// `model`'s `generate_text`, bounded: its answer, the failure it ended
/// with, or an [`InferenceTimeoutError`] after [`INFERENCE_TIMEOUT`].
///
/// While the call is awaited `on_heartbeat` is called every
/// [`INFERENCE_HEARTBEAT`]. It says the job is alive, and nothing of how far
/// the call has got: nobody knows that. Unsaid, a text that is one piece
/// would be silent from the job's first call to its last, and whoever follows
/// the job would take that for a job that died. The call is a span of `kb`'s,
/// `inference:text`, from the request to its answer or its bound.
///
/// A caller that stops waiting ends the call, and nothing reports of it
/// afterwards.
pub async fn bounded_generate_text(
    kb: &KbDid,
    model: &impl InferenceClient,
    prompt: &str,
    max_tokens: u64,
    temperature: f64,
    on_heartbeat: impl FnMut(),
) -> Result<InferenceResponse, CallError> {
    bounded(
        Generation::Text,
        kb,
        model,
        max_tokens,
        Box::pin(model.generate_text(prompt, max_tokens, temperature)),
        on_heartbeat,
    )
    .await
}

/// `model`'s `generate_structured`, bounded as [`bounded_generate_text`] is.
/// Its span is `inference:structured`.
pub async fn bounded_generate_structured(
    kb: &KbDid,
    model: &impl InferenceClient,
    prompt: &str,
    max_tokens: u64,
    temperature: f64,
    element: &Map<String, Value>,
    on_heartbeat: impl FnMut(),
) -> Result<StructuredResponse, CallError> {
    bounded(
        Generation::Structured,
        kb,
        model,
        max_tokens,
        Box::pin(model.generate_structured(prompt, max_tokens, temperature, element)),
        on_heartbeat,
    )
    .await
}

/// What `asking` answers, where it answers within the bound: in a span of
/// its own, and reported on while it is awaited.
///
/// The span is around the whole call, so that a failure, the bound's among
/// them, is recorded on it.
///
/// The call is held by its address. Each async function a future goes
/// through keeps it again, and a provider's, kept in full all the way up to
/// the job, is more than a thread's stack holds in a debug build.
async fn bounded<Answer>(
    generation: Generation,
    kb: &KbDid,
    model: &impl InferenceClient,
    max_tokens: u64,
    mut asking: Pin<Box<impl Future<Output = Result<Answer, InferenceError>>>>,
    mut on_heartbeat: impl FnMut(),
) -> Result<Answer, CallError> {
    let held = async {
        let began = Instant::now();
        let mut bound = pin!(sleep_until(began + INFERENCE_TIMEOUT));
        // By the clock, and not by how long the last report took.
        let mut beat = interval_at(began + INFERENCE_HEARTBEAT, INFERENCE_HEARTBEAT);
        loop {
            tokio::select! {
                biased;
                answered = &mut asking => return answered.map_err(CallError::from),
                () = &mut bound => break,
                _ = beat.tick() => on_heartbeat(),
            }
        }
        let (provider, named) = (model.provider().as_str(), model.model_id());
        // What was ended is said in the log: a request given up without a word is a cost nobody can find.
        said::ended_at_the_bound(provider, named).write();
        Err(InferenceTimeoutError::new(format!(
            "Inference call timed out after {} minutes ({provider}:{named}) — failing the job to keep the claim loop live",
            INFERENCE_TIMEOUT.as_secs() / 60
        ))
        .into())
    };
    generating(generation, kb, model, max_tokens, held).await
}
