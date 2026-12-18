//! How a call to a model fails: the four failures every driver gives alike,
//! so that what a worker decides by one does not depend on the provider,
//! and anything else, as it came.
//!
//! A failure's words are Protocol's (`worker/messages`), through the SDK's
//! texts, where Protocol states them. Which class a worker reports a failure
//! as is the worker's to decide, by Protocol's `worker/failure-class-cases`:
//! here are only the failures that table names of a driver, and what each
//! carries.

use std::fmt;

use xynolog::service_texts::worker_messages_errors_unreadable;

/// A reply that could not be read as the array asked for, or that came
/// back empty.
///
/// It is never turned into an empty array: empty is an answer of its own.
///
/// `stop_reason` is the provider's. `max_tokens` is a reply cut off by the
/// budget: the same request is cut off the same way again, so asking again is
/// wasted. Any other reason is a model that misbehaved, and asking again may
/// get an answer. An empty reply is one of these too: a model that reasons
/// out of sight can spend the whole budget before the first character of its
/// answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredReadError {
    message: String,
    pub stop_reason: String,
}

impl StructuredReadError {
    /// The failure of a reply that could not be read: `detail` says why, in
    /// one of Protocol's `details` where one says it, and `stop_reason` is
    /// why the model stopped.
    pub fn new(detail: &str, stop_reason: &str) -> StructuredReadError {
        StructuredReadError {
            message: worker_messages_errors_unreadable(detail, stop_reason),
            stop_reason: stop_reason.to_owned(),
        }
    }
}

impl fmt::Display for StructuredReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StructuredReadError {}

/// A structured generation asked of a model not known to hold a reply to a
/// schema, refused before any generation is asked for.
///
/// A generation the provider does not hold to the schema can come back
/// unreadable, and an unreadable reply taken for an empty one completes a job
/// that found nothing, so a driver refuses rather than ask. No attempt
/// changes what is known of the model, so asking again is wasted.
///
/// The message is the driver's own, and names the model. The failure carries
/// nothing else: whoever has it holds the client, which says its model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredUnsupportedError {
    message: String,
}

impl StructuredUnsupportedError {
    pub fn new(message: String) -> StructuredUnsupportedError {
        StructuredUnsupportedError { message }
    }
}

impl fmt::Display for StructuredUnsupportedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StructuredUnsupportedError {}

/// The provider answered a request with an HTTP status that refuses it.
///
/// The request is a generation, or a discovery: `limits`, and whatever a
/// driver learns with it. `status` is what a caller decides a retry by, and
/// it does not depend on which provider refused.
///
/// A refused discovery says in its message what was being learned, the
/// status, and the provider's own words for the refusal. A discovery that
/// fails with no status (a connection that ended, an answer that does not
/// state what was asked) is not one of these: it is `InferenceError::Other`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderStatusError {
    message: String,
    pub status: u16,
}

impl ProviderStatusError {
    pub fn new(message: String, status: u16) -> ProviderStatusError {
        ProviderStatusError { message, status }
    }
}

impl fmt::Display for ProviderStatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderStatusError {}

/// The provider withheld its answer.
///
/// It had the request, and chose to give no answer, or to end one it had
/// begun: a refusal, a content filter. Whatever the reply carried is no
/// answer, and is not passed on: a caller that got it as text would keep a
/// refusal as a document.
///
/// The message is the driver's own. `reason` is the provider's own word for
/// what it did, as it stated it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderWithheldError {
    message: String,
    pub reason: String,
}

impl ProviderWithheldError {
    pub fn new(message: String, reason: String) -> ProviderWithheldError {
        ProviderWithheldError { message, reason }
    }
}

impl fmt::Display for ProviderWithheldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderWithheldError {}

/// How a call to a model failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InferenceError {
    StructuredRead(StructuredReadError),
    StructuredUnsupported(StructuredUnsupportedError),
    ProviderStatus(ProviderStatusError),
    ProviderWithheld(ProviderWithheldError),
    /// Anything else, with no status: a provider that could not be reached,
    /// a connection that ended, an answer that does not state what was
    /// asked. The words say what failed, and what caused it where something
    /// did.
    Other(String),
}

impl fmt::Display for InferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InferenceError::StructuredRead(failure) => failure.fmt(f),
            InferenceError::StructuredUnsupported(failure) => failure.fmt(f),
            InferenceError::ProviderStatus(failure) => failure.fmt(f),
            InferenceError::ProviderWithheld(failure) => failure.fmt(f),
            InferenceError::Other(said) => f.write_str(said),
        }
    }
}

impl std::error::Error for InferenceError {}

impl From<StructuredReadError> for InferenceError {
    fn from(failure: StructuredReadError) -> InferenceError {
        InferenceError::StructuredRead(failure)
    }
}

impl From<StructuredUnsupportedError> for InferenceError {
    fn from(failure: StructuredUnsupportedError) -> InferenceError {
        InferenceError::StructuredUnsupported(failure)
    }
}

impl From<ProviderStatusError> for InferenceError {
    fn from(failure: ProviderStatusError) -> InferenceError {
        InferenceError::ProviderStatus(failure)
    }
}

impl From<ProviderWithheldError> for InferenceError {
    fn from(failure: ProviderWithheldError) -> InferenceError {
        InferenceError::ProviderWithheld(failure)
    }
}
