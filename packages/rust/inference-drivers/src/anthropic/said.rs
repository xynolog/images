//! The lines this driver logs of each generation it asks for, and of what
//! comes of it.

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_logged_anthropic_answered_fields_model,
    worker_messages_logged_anthropic_answered_fields_stop_reason,
    worker_messages_logged_anthropic_answered_fields_text_length,
    worker_messages_logged_anthropic_answered_structured_fields_items,
    worker_messages_logged_anthropic_answered_structured_fields_model,
    worker_messages_logged_anthropic_answered_structured_fields_stop_reason,
    worker_messages_logged_anthropic_asked_fields_max_tokens,
    worker_messages_logged_anthropic_asked_fields_model,
    worker_messages_logged_anthropic_asked_fields_prompt_length,
    worker_messages_logged_anthropic_asked_structured_fields_max_tokens,
    worker_messages_logged_anthropic_asked_structured_fields_model,
    worker_messages_logged_anthropic_asked_structured_fields_prompt_length,
    worker_messages_logged_anthropic_empty_fields_model,
    worker_messages_logged_anthropic_empty_fields_stop_reason,
    worker_messages_logged_withheld_fields_model,
    worker_messages_logged_withheld_fields_stop_reason,
};
use xynolog_inference::said::line;
use xynolog_logging::Line;

use super::reply::Reply;

/// How long `text` is, in code points, in decimal digits.
fn length(text: &str) -> String {
    text.chars().count().to_string()
}

/// Text asked of `model`. `temperature` is the caller's, and is not sent.
pub(super) fn asked(model: &str, prompt: &str, max_tokens: u64, temperature: f64) -> Line {
    line(
        "anthropic-asked",
        [
            (
                "model",
                json!(worker_messages_logged_anthropic_asked_fields_model(model)),
            ),
            (
                "promptLength",
                json!(worker_messages_logged_anthropic_asked_fields_prompt_length(
                    &length(prompt)
                )),
            ),
            (
                "maxTokens",
                json!(worker_messages_logged_anthropic_asked_fields_max_tokens(
                    &max_tokens.to_string()
                )),
            ),
            ("temperature", json!(temperature)),
        ],
    )
}

/// An array asked of `model`. `temperature` is the caller's, and is not
/// sent.
pub(super) fn asked_structured(
    model: &str,
    prompt: &str,
    max_tokens: u64,
    temperature: f64,
) -> Line {
    line(
        "anthropic-asked-structured",
        [
            (
                "model",
                json!(worker_messages_logged_anthropic_asked_structured_fields_model(model)),
            ),
            (
                "promptLength",
                json!(
                    worker_messages_logged_anthropic_asked_structured_fields_prompt_length(
                        &length(prompt)
                    )
                ),
            ),
            (
                "maxTokens",
                json!(
                    worker_messages_logged_anthropic_asked_structured_fields_max_tokens(
                        &max_tokens.to_string()
                    )
                ),
            ),
            ("temperature", json!(temperature)),
        ],
    )
}

/// `text` answered by `model` in `reply`.
pub(super) fn answered(model: &str, text: &str, reply: &Reply) -> Line {
    line(
        "anthropic-answered",
        [
            (
                "model",
                json!(worker_messages_logged_anthropic_answered_fields_model(
                    model
                )),
            ),
            (
                "textLength",
                json!(worker_messages_logged_anthropic_answered_fields_text_length(&length(text))),
            ),
            (
                "stopReason",
                json!(
                    worker_messages_logged_anthropic_answered_fields_stop_reason(
                        reply.stop_reason()
                    )
                ),
            ),
            ("requestId", json!(reply.request_id)),
        ],
    )
}

/// An array of `items` elements answered by `model` in `reply`.
pub(super) fn answered_structured(model: &str, items: usize, reply: &Reply) -> Line {
    line(
        "anthropic-answered-structured",
        [
            (
                "model",
                json!(worker_messages_logged_anthropic_answered_structured_fields_model(model)),
            ),
            (
                "items",
                json!(
                    worker_messages_logged_anthropic_answered_structured_fields_items(
                        &items.to_string()
                    )
                ),
            ),
            (
                "stopReason",
                json!(
                    worker_messages_logged_anthropic_answered_structured_fields_stop_reason(
                        reply.stop_reason()
                    )
                ),
            ),
            ("requestId", json!(reply.request_id)),
        ],
    )
}

/// `reply`, of `model`, with nothing in it.
pub(super) fn empty(model: &str, reply: &Reply) -> Line {
    line(
        "anthropic-empty",
        [
            (
                "model",
                json!(worker_messages_logged_anthropic_empty_fields_model(model)),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_anthropic_empty_fields_stop_reason(
                    reply.stop_reason()
                )),
            ),
            ("contentTypes", Value::Array(reply.content_types())),
        ],
    )
}

/// An answer of `model`'s that the provider withheld, as one of `category`.
pub(super) fn withheld(model: &str, category: Option<&str>) -> Line {
    line(
        "withheld",
        [
            (
                "model",
                json!(worker_messages_logged_withheld_fields_model(model)),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_withheld_fields_stop_reason()),
            ),
            ("category", json!(category)),
        ],
    )
}
