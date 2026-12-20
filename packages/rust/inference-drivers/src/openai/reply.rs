//! What the API answers a generation with, as the JSON it writes
//! (WORKER-SERVICE.md D27, F4, F12).

use serde_json::Value;
use xynolog::service_texts::worker_messages_details_empty;
use xynolog_inference::error::{InferenceError, StructuredReadError};
use xynolog_inference::tokens::Counts;

use super::said;
use crate::hosted::{Answered, Hosted, UNKNOWN, explained, stated};

/// The codes of a generation that failed which say the provider blocked what
/// was asked. No other is known to say so, and none is called so: a job whose
/// answer was withheld is never tried again.
const BLOCKED: [&str; 4] = [
    "invalid_prompt",
    "bio_policy",
    "misalignment_policy_violation",
    "image_content_policy_violation",
];

/// What the model `hosted` is answered in the reply `said`, whose request
/// the provider names `request_id`, and what it cost.
pub(super) fn answered(hosted: &Hosted, said: &Value, request_id: Option<String>) -> Answered {
    let stop_reason = stop_reason(said);
    Answered {
        text: text_of(hosted, said, stop_reason),
        stop_reason: stop_reason.to_owned(),
        request_id,
        counts: Counts::read(Some(&said["usage"]), "input_tokens", "output_tokens"),
    }
}

/// The one text of the reply's final answer. Whatever a reply carries that
/// the provider withheld is no answer, and of several texts none is chosen.
fn text_of(hosted: &Hosted, said: &Value, stop_reason: &str) -> Result<String, InferenceError> {
    if said["status"] == "failed" {
        let error = &said["error"];
        let explanation = stated(&error["message"]);
        return Err(match stated(&error["code"]) {
            Some(code) if BLOCKED.contains(&code) => {
                hosted.withheld(code, None, &explained(explanation))
            }
            code => hosted.failed(code, explanation),
        });
    }
    if said["status"] == "incomplete" && stop_reason == "content_filter" {
        return Err(hosted.withheld(stop_reason, None, ""));
    }
    let parts = final_parts(said);
    if let Some(refusal) = parts.iter().find(|part| part["type"] == "refusal") {
        let words = explained(stated(&refusal["refusal"]));
        return Err(hosted.withheld("refusal", None, &words));
    }
    let texts: Vec<&Value> = parts
        .into_iter()
        .filter(|part| part["type"] == "output_text")
        .collect();
    if texts.len() > 1 {
        return Err(hosted.several(stop_reason, texts.len()));
    }
    let text = texts.first().and_then(|part| stated(&part["text"]));
    text.map(str::to_owned).ok_or_else(|| {
        let types = output(said).map(|item| item["type"].clone()).collect();
        said::empty(&hosted.model, stop_reason, types).write();
        StructuredReadError::new(&worker_messages_details_empty(), stop_reason).into()
    })
}

/// The items of a reply's output: its messages, and whatever else the model
/// put there.
fn output(said: &Value) -> impl Iterator<Item = &Value> {
    let items = said["output"].as_array().into_iter().flatten();
    items.filter(|item| item.is_object())
}

/// The parts of a reply's final answer. What a model says on the way to it
/// is a message of another phase.
fn final_parts(said: &Value) -> Vec<&Value> {
    output(said)
        .filter(|item| item["type"] == "message")
        .filter(|item| item["phase"].is_null() || item["phase"] == "final_answer")
        .filter_map(|item| item["content"].as_array())
        .flatten()
        .collect()
}

/// Why the model stopped: in this crate's words where it finished or was cut
/// off, and in the provider's own otherwise. The API states no such reason,
/// but a status, and one of its own where that is `incomplete`.
fn stop_reason(said: &Value) -> &str {
    match stated(&said["status"]) {
        Some("completed") => "end_turn",
        Some("incomplete") => match stated(&said["incomplete_details"]["reason"]) {
            Some("max_output_tokens") => "max_tokens",
            Some(other) => other,
            None => "incomplete",
        },
        Some(other) => other,
        None => UNKNOWN,
    }
}
