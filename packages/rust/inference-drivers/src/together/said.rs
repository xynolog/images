//! The lines this driver logs that no other provider's does.

use serde_json::json;
use xynolog::service_texts::{
    worker_messages_logged_together_empty_fields_model,
    worker_messages_logged_together_empty_fields_stop_reason,
    worker_messages_logged_together_thinking_fields_model,
    worker_messages_logged_together_thinking_fields_thinking_chars,
    worker_messages_logged_together_window_fields_context_tokens,
    worker_messages_logged_together_window_fields_model,
};
use xynolog_inference::said::line;
use xynolog_logging::Line;

/// An answer of `model`'s with no text, which stopped for `stop_reason`, and
/// how long the thinking beside it is, where there is any.
pub(super) fn empty(model: &str, stop_reason: &str, thinking_chars: Option<usize>) -> Line {
    line(
        "together-empty",
        [
            (
                "model",
                json!(worker_messages_logged_together_empty_fields_model(model)),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_together_empty_fields_stop_reason(
                    stop_reason
                )),
            ),
            ("thinkingChars", json!(thinking_chars)),
        ],
    )
}

/// An answer of `model`'s that carries this much thinking, though it was
/// asked for none.
pub(super) fn thinking(model: &str, chars: usize) -> Line {
    line(
        "together-thinking",
        [
            (
                "model",
                json!(worker_messages_logged_together_thinking_fields_model(model)),
            ),
            (
                "thinkingChars",
                json!(
                    worker_messages_logged_together_thinking_fields_thinking_chars(
                        &chars.to_string()
                    )
                ),
            ),
        ],
    )
}

/// `model` is listed with no window, and `context_tokens` is the one the
/// model catalogue states.
pub(super) fn window(model: &str, context_tokens: u64) -> Line {
    line(
        "together-window",
        [
            (
                "model",
                json!(worker_messages_logged_together_window_fields_model(model)),
            ),
            (
                "contextTokens",
                json!(
                    worker_messages_logged_together_window_fields_context_tokens(
                        &context_tokens.to_string()
                    )
                ),
            ),
        ],
    )
}
