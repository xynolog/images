//! Reading a model's reply as the JSON array it was asked for. Every
//! driver, and the mock, reads one this way.

use serde_json::Value;
use xynolog::service_texts::{worker_messages_details_not_array, worker_messages_details_not_json};

use crate::error::StructuredReadError;

/// `text` as the array it is. Fails, carrying `stop_reason`, for anything
/// else: text that is not JSON, with the parser's failure as its source, and
/// JSON that is not an array.
///
/// Whatever does not read as an array fails, and is never taken for an empty
/// one: "the model could not be read" and "the model found nothing" are
/// different results. A reply cut off by its budget arrives here as JSON
/// that does not parse, and its stop reason says so.
pub fn read_array(text: &str, stop_reason: &str) -> Result<Vec<Value>, StructuredReadError> {
    // serde_json refuses what the Python SDK's `json_value` refuses: a bare NaN or infinity, a raw control
    // character or half a surrogate pair in a string, and a number past the greatest double. It reads what that
    // reads, down to its own bound on depth, which is the Rust SDK's.
    let read: Value = serde_json::from_str(text).map_err(|unparsed| {
        StructuredReadError::caused_by(&worker_messages_details_not_json(), stop_reason, unparsed)
    })?;
    let kind = match read {
        Value::Array(items) => return Ok(items),
        Value::Object(_) => "object",
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Null => "null",
    };
    Err(StructuredReadError::new(
        &worker_messages_details_not_array(kind),
        stop_reason,
    ))
}
