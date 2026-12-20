//! The lines this driver logs of each generation it asks for, and of what
//! comes of it.

use reqwest::StatusCode;
use serde_json::json;
use xynolog::service_texts::{
    worker_messages_logged_ollama_answered_fields_model,
    worker_messages_logged_ollama_answered_fields_stop_reason,
    worker_messages_logged_ollama_answered_fields_text_length,
    worker_messages_logged_ollama_asked_fields_max_tokens,
    worker_messages_logged_ollama_asked_fields_model,
    worker_messages_logged_ollama_asked_fields_prompt_length,
    worker_messages_logged_ollama_empty_fields_model,
    worker_messages_logged_ollama_empty_fields_stop_reason,
    worker_messages_logged_ollama_refused_fields_body,
    worker_messages_logged_ollama_refused_fields_model,
    worker_messages_logged_ollama_refused_fields_status,
    worker_messages_logged_ollama_thinking_fields_model,
    worker_messages_logged_ollama_thinking_fields_thinking_chars,
};
use xynolog_inference::said::line;
use xynolog_logging::Line;

/// A generation asked of `model`: an array where it is `structured`, and a
/// text where it is not.
pub(super) fn asked(
    model: &str,
    prompt: &str,
    max_tokens: u64,
    temperature: f64,
    structured: bool,
) -> Line {
    let length = prompt.chars().count().to_string();
    let max_tokens = max_tokens.to_string();
    line(
        "ollama-asked",
        [
            (
                "model",
                json!(worker_messages_logged_ollama_asked_fields_model(model)),
            ),
            (
                "promptLength",
                json!(worker_messages_logged_ollama_asked_fields_prompt_length(
                    &length
                )),
            ),
            (
                "maxTokens",
                json!(worker_messages_logged_ollama_asked_fields_max_tokens(
                    &max_tokens
                )),
            ),
            ("temperature", json!(temperature)),
            ("structured", json!(structured)),
        ],
    )
}

/// `model` reasoned for `chars` code points, though it was asked not to.
pub(super) fn thinking(model: &str, chars: usize) -> Line {
    line(
        "ollama-thinking",
        [
            (
                "model",
                json!(worker_messages_logged_ollama_thinking_fields_model(model)),
            ),
            (
                "thinkingChars",
                json!(
                    worker_messages_logged_ollama_thinking_fields_thinking_chars(
                        &chars.to_string()
                    )
                ),
            ),
        ],
    )
}

/// A generation of `model` refused with `status`, and the `body` said.
pub(super) fn refused(model: &str, status: StatusCode, body: &str) -> Line {
    line(
        "ollama-refused",
        [
            (
                "model",
                json!(worker_messages_logged_ollama_refused_fields_model(model)),
            ),
            (
                "status",
                json!(worker_messages_logged_ollama_refused_fields_status(
                    status.as_str()
                )),
            ),
            (
                "body",
                json!(worker_messages_logged_ollama_refused_fields_body(body)),
            ),
        ],
    )
}

/// An answer of `model` with no text, which stopped for `stop_reason`, and
/// how many code points it reasoned for, where it did.
pub(super) fn empty(model: &str, stop_reason: &str, thinking_chars: Option<usize>) -> Line {
    line(
        "ollama-empty",
        [
            (
                "model",
                json!(worker_messages_logged_ollama_empty_fields_model(model)),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_ollama_empty_fields_stop_reason(
                    stop_reason
                )),
            ),
            ("thinkingChars", json!(thinking_chars)),
        ],
    )
}

/// `model` answered with `text`, and stopped for `stop_reason`.
pub(super) fn answered(model: &str, text: &str, stop_reason: &str) -> Line {
    let length = text.chars().count().to_string();
    line(
        "ollama-answered",
        [
            (
                "model",
                json!(worker_messages_logged_ollama_answered_fields_model(model)),
            ),
            (
                "textLength",
                json!(worker_messages_logged_ollama_answered_fields_text_length(
                    &length
                )),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_ollama_answered_fields_stop_reason(
                    stop_reason
                )),
            ),
        ],
    )
}
