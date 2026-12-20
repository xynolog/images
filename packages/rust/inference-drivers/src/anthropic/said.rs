//! The one line this driver logs that no other provider's does.

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_logged_anthropic_empty_fields_model,
    worker_messages_logged_anthropic_empty_fields_stop_reason,
};
use xynolog_inference::said::line;
use xynolog_logging::Line;

use super::reply::Reply;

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
