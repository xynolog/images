//! What the API answers a generation with, as the JSON it writes, and what
//! it says of a wait in refusing one.

use serde_json::Value;
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_details_several,
    worker_messages_errors_withheld, worker_messages_stop_details_explanation,
    worker_messages_stop_details_prompt_blocked,
};
use xynolog_inference::error::{InferenceError, ProviderWithheldError, StructuredReadError};
use xynolog_inference::said::{several, withheld};
use xynolog_inference::tokens::Counts;

use super::{PROVIDER, said};
use crate::hosted::{Answered, UNKNOWN};
use crate::requests::StatedWait;

/// The reasons a candidate stops for that say the provider withheld its
/// answer, or ended one it had begun (WORKER-SERVICE.md F12). No other is
/// known to say so, and none is called so: a job whose answer was withheld is
/// never tried again.
const WITHHELD: [&str; 8] = [
    "SAFETY",
    "RECITATION",
    "LANGUAGE",
    "BLOCKLIST",
    "PROHIBITED_CONTENT",
    "SPII",
    "ESCALATION",
    "PUP_LIMITED_DISABLED",
];

/// What `model` answered in the reply `said`, and what it cost.
pub(super) fn answered(model: &str, said: &Value) -> Answered {
    let candidates = candidates(said);
    let candidate = candidates.first().copied().unwrap_or(&Value::Null);
    Answered {
        text: text_of(model, said, &candidates),
        stop_reason: stop_reason(candidate).to_owned(),
        request_id: said["responseId"].as_str().map(str::to_owned),
        counts: counts(&said["usageMetadata"]),
    }
}

/// The candidates of a reply: none, where the provider blocked the prompt.
fn candidates(said: &Value) -> Vec<&Value> {
    let candidates = said["candidates"].as_array().into_iter().flatten();
    candidates.filter(|each| each.is_object()).collect()
}

/// The text of the one candidate. Whatever a reply carries that the
/// provider withheld is no answer, and of several answers none is chosen.
fn text_of(model: &str, said: &Value, candidates: &[&Value]) -> Result<String, InferenceError> {
    if let Some(reason) = stated(&said["promptFeedback"]["blockReason"]) {
        let why = worker_messages_stop_details_prompt_blocked();
        return Err(withheld_for(model, reason, &why));
    }
    let candidate = candidates.first().copied().unwrap_or(&Value::Null);
    if let Some(reason) = stated(&candidate["finishReason"])
        && WITHHELD.contains(&reason)
    {
        let why = stated(&candidate["finishMessage"])
            .map_or_else(String::new, worker_messages_stop_details_explanation);
        return Err(withheld_for(model, reason, &why));
    }
    let stop_reason = stop_reason(candidate);
    if candidates.len() > 1 {
        several(PROVIDER, model, stop_reason, candidates.len()).write();
        let detail = worker_messages_details_several(&candidates.len().to_string());
        return Err(StructuredReadError::new(&detail, stop_reason).into());
    }
    let text = written(candidate);
    if text.is_empty() {
        // Thinking is counted against the length asked for: a model can spend all of it before it answers.
        let thoughts = said["usageMetadata"]["thoughtsTokenCount"].as_u64();
        said::empty(model, stop_reason, thoughts).write();
        return Err(StructuredReadError::new(&worker_messages_details_empty(), stop_reason).into());
    }
    Ok(text)
}

/// What a candidate answers: the text of its parts, joined, but of those
/// that hold what the model thought.
fn written(candidate: &Value) -> String {
    let parts = candidate["content"]["parts"].as_array();
    parts
        .into_iter()
        .flatten()
        .filter(|part| part["thought"] != true)
        .filter_map(|part| part["text"].as_str())
        .collect()
}

/// Why a candidate stopped: in this crate's words where it ended its turn or
/// was cut off, and in the provider's own otherwise.
fn stop_reason(candidate: &Value) -> &str {
    match stated(&candidate["finishReason"]) {
        Some("STOP") => "end_turn",
        Some("MAX_TOKENS") => "max_tokens",
        Some(other) => other,
        None => UNKNOWN,
    }
}

/// The answer of `model` withheld for `reason`, which `why` says more of.
fn withheld_for(model: &str, reason: &str, why: &str) -> InferenceError {
    withheld(model, reason, None).write();
    let refusal = worker_messages_errors_withheld(reason, why);
    ProviderWithheldError::new(refusal, reason.to_owned()).into()
}

/// The text `value` is, where it is one and says anything.
fn stated(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

/// What `usage` counts. What was written is the answer's tokens and the
/// thoughts' together, which the API counts apart: it leaves out a count of
/// nothing, so either alone is the whole.
fn counts(usage: &Value) -> Counts {
    let Counts { input, output } =
        Counts::read(Some(usage), "promptTokenCount", "candidatesTokenCount");
    let thoughts = usage["thoughtsTokenCount"].as_u64();
    let written = [output, thoughts].into_iter().flatten();
    Counts {
        input,
        output: written.reduce(u64::saturating_add),
    }
}

/// The wait the `body` of a refusal states, in one of its details.
pub(super) fn wait_in(body: &[u8]) -> Option<StatedWait> {
    let refusal: Value = serde_json::from_slice(body).ok()?;
    let details = refusal["error"]["details"].as_array()?;
    let retry = details
        .iter()
        .find(|each| each["@type"] == "type.googleapis.com/google.rpc.RetryInfo")?;
    let delay = retry["retryDelay"].as_str()?;
    Some(StatedWait::RetryDelay(delay.to_owned()))
}
