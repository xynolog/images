//! Reading a model's reply as the JSON array it was asked for. Every
//! driver, and the mock, reads one this way.

use serde_json::Value;

use crate::error::StructuredReadError;

/// `text` as the array it is. Fails, carrying `stop_reason`, for anything
/// else: text that is not JSON, and JSON that is not an array.
///
/// Whatever does not read as an array fails, and is never taken for an empty
/// one: "the model could not be read" and "the model found nothing" are
/// different results. A reply cut off by its budget arrives here as JSON
/// that does not parse, and its stop reason says so.
pub fn read_array(text: &str, stop_reason: &str) -> Result<Vec<Value>, StructuredReadError> {
    let _ = (text, stop_reason);
    todo!()
}
