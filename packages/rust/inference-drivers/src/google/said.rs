//! The one line this driver logs that no other provider's does.

use serde_json::json;
use xynolog::service_texts::{
    worker_messages_logged_google_empty_fields_model,
    worker_messages_logged_google_empty_fields_stop_reason,
};
use xynolog_inference::said::line;
use xynolog_logging::Line;

/// An answer of `model`'s with nothing in it, which stopped for
/// `stop_reason`, and the tokens it spent thinking, where the provider
/// counted them.
pub(super) fn empty(model: &str, stop_reason: &str, thoughts: Option<u64>) -> Line {
    line(
        "google-empty",
        [
            (
                "model",
                json!(worker_messages_logged_google_empty_fields_model(model)),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_google_empty_fields_stop_reason(
                    stop_reason
                )),
            ),
            ("thoughtsTokens", json!(thoughts)),
        ],
    )
}
