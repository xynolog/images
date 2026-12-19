//! The bound on one call to a model: no call waits forever.

use std::fmt;

/// How long one call to a model is given. A slow local model on a large
/// prompt runs for minutes, and not for tens of them.
pub(crate) const INFERENCE_TIMEOUT_SECONDS: u64 = 10 * 60;

/// The bound ran out before the model answered. It says nothing about the
/// request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferenceTimeoutError {
    message: String,
}

impl InferenceTimeoutError {
    pub fn new(message: String) -> InferenceTimeoutError {
        InferenceTimeoutError { message }
    }
}

impl fmt::Display for InferenceTimeoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for InferenceTimeoutError {}
