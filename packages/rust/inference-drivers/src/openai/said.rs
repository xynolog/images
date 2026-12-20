//! The one line this driver logs that no other provider's does.

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_logged_openai_empty_fields_model,
    worker_messages_logged_openai_empty_fields_stop_reason,
};
use xynolog_inference::said::line;
use xynolog_logging::Line;

/// An answer of `model`'s with no final text, which stopped for
/// `stop_reason`, and the type of each item it holds instead.
pub(super) fn empty(model: &str, stop_reason: &str, types: Vec<Value>) -> Line {
    line(
        "openai-empty",
        [
            (
                "model",
                json!(worker_messages_logged_openai_empty_fields_model(model)),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_openai_empty_fields_stop_reason(
                    stop_reason
                )),
            ),
            ("outputTypes", Value::Array(types)),
        ],
    )
}
