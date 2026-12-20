//! What the API answers a generation with, as the JSON it writes
//! (WORKER-SERVICE.md D27, F4).
//!
//! It has no word for an answer withheld: a model that will not answer says
//! so in its text, and stops as one that finished.

use serde_json::Value;
use xynolog::service_texts::worker_messages_details_empty;
use xynolog_inference::error::{InferenceError, StructuredReadError};
use xynolog_inference::tokens::Counts;

use super::said;
use crate::hosted::{Answered, Hosted, UNKNOWN, stated};

/// What the model `hosted`, whose thinking was `turned_off` where it can be,
/// is answered in the reply `said`, and what it cost.
pub(super) fn answered(hosted: &Hosted, said: &Value, turned_off: bool) -> Answered {
    let choices = said["choices"].as_array().map_or(&[][..], Vec::as_slice);
    let stop_reason = stop_reason(choices.first().unwrap_or(&Value::Null));
    Answered {
        text: text_of(hosted, choices, stop_reason, turned_off),
        stop_reason: stop_reason.to_owned(),
        // No header names the request: a reply's own name is all that tells one from another.
        request_id: stated(&said["id"]).map(str::to_owned),
        counts: Counts::read(Some(&said["usage"]), "prompt_tokens", "completion_tokens"),
    }
}

/// The text of the one choice. Of several none is chosen, and a model's
/// thinking, which comes beside its text, is no answer.
fn text_of(
    hosted: &Hosted,
    choices: &[Value],
    stop_reason: &str,
    turned_off: bool,
) -> Result<String, InferenceError> {
    if choices.len() > 1 {
        return Err(hosted.several(stop_reason, choices.len()));
    }
    let message = choices.first().map_or(&Value::Null, |one| &one["message"]);
    let thinking = thinking_chars(message);
    if let (true, Some(chars)) = (turned_off, thinking) {
        said::thinking(&hosted.model, chars).write();
    }
    stated(&message["content"])
        .map(str::to_owned)
        .ok_or_else(|| {
            said::empty(&hosted.model, stop_reason, thinking).write();
            StructuredReadError::new(&worker_messages_details_empty(), stop_reason).into()
        })
}

/// How long the thinking beside a `message`'s text is, in code points, under
/// either name the API has for it, where there is any.
fn thinking_chars(message: &Value) -> Option<usize> {
    let chars = ["reasoning", "reasoning_content"]
        .into_iter()
        .filter_map(|named| message[named].as_str())
        .map(|thinking| thinking.chars().count())
        .sum();
    (chars > 0).then_some(chars)
}

/// Why the model stopped at `choice`: in this crate's words where it
/// finished or was cut off, and in the provider's own otherwise.
fn stop_reason(choice: &Value) -> &str {
    match stated(&choice["finish_reason"]) {
        Some("stop" | "eos") => "end_turn",
        Some("length") => "max_tokens",
        Some(other) => other,
        None => UNKNOWN,
    }
}
