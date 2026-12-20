//! How a call to a model fails: the failures every driver gives alike, so
//! that what a worker decides by one does not depend on the provider.
//!
//! A failure's words are Protocol's (`worker/messages`), through the SDK's
//! texts, where Protocol states them. Which class a worker reports a failure
//! as is the worker's to decide, by Protocol's `worker/failure-class-cases`:
//! here are the failures that table names of a driver, the four it names of
//! none (a request that went unanswered, a generation its provider says
//! failed, limits a provider did not state, and a caller's schema that a
//! provider would not hold a reply to), and what each carries.

use std::fmt;
use std::sync::Arc;

use xynolog::service_texts::{
    worker_messages_errors_over_window, worker_messages_errors_unreadable,
};

use crate::estimate::OverWindow;
use crate::schema::ElementSchemaError;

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
///
/// Where reading it failed beneath (a parser's failure), that is its source.
#[derive(Debug, Clone)]
pub struct StructuredReadError {
    message: String,
    pub stop_reason: String,
    // Shared, not boxed: a failure here is Clone.
    cause: Option<Arc<dyn std::error::Error + Send + Sync>>,
}

impl StructuredReadError {
    /// The failure of a reply that could not be read, where nothing failed
    /// beneath it (JSON that is no array, an empty reply): `detail` says why,
    /// in one of Protocol's `details` where one says it, and `stop_reason` is
    /// why the model stopped.
    pub fn new(detail: &str, stop_reason: &str) -> StructuredReadError {
        StructuredReadError {
            message: worker_messages_errors_unreadable(detail, stop_reason),
            stop_reason: stop_reason.to_owned(),
            cause: None,
        }
    }

    /// The failure of a reply that could not be read because `cause` failed
    /// reading it, kept as its source.
    pub fn caused_by(
        detail: &str,
        stop_reason: &str,
        cause: impl std::error::Error + Send + Sync + 'static,
    ) -> StructuredReadError {
        StructuredReadError {
            message: worker_messages_errors_unreadable(detail, stop_reason),
            stop_reason: stop_reason.to_owned(),
            cause: Some(Arc::new(cause)),
        }
    }
}

impl fmt::Display for StructuredReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StructuredReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause
            .as_deref()
            .map(|cause| cause as &(dyn std::error::Error + 'static))
    }
}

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
/// status, and the provider's own words for the refusal. A request that
/// fails with no status is not one of these: it is a
/// `ProviderUnansweredError`, or, for a discovery answered without its
/// limits, a `LimitsUnstatedError`.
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

/// A request to the provider that ended with no whole answer, and with no
/// status that refused it: a provider that could not be reached, a connection
/// that ended, a request that ran out of time, or an answer's stream that
/// ended partway.
///
/// The request is a generation, or a discovery. The message is the driver's
/// own, and says what was asked; `cause` is what ended it, and is the
/// failure's source alone, so that a log line that follows the source chain
/// says each once.
#[derive(Debug, Clone)]
pub struct ProviderUnansweredError {
    message: String,
    // Shared, not boxed: a discovery's failure is every caller's that waited on it.
    cause: Arc<dyn std::error::Error + Send + Sync>,
}

impl ProviderUnansweredError {
    pub fn new(
        message: String,
        cause: impl std::error::Error + Send + Sync + 'static,
    ) -> ProviderUnansweredError {
        ProviderUnansweredError {
            message,
            cause: Arc::new(cause),
        }
    }
}

impl fmt::Display for ProviderUnansweredError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderUnansweredError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.cause)
    }
}

/// The provider answered a generation by saying that it failed, for a
/// reason that withholds nothing: an error it reported in the stream of an
/// answer it had begun.
///
/// No status refused it, and nothing failed beneath it: the message is the
/// driver's own, and holds the provider's code and its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderFailedError {
    message: String,
}

impl ProviderFailedError {
    pub fn new(message: String) -> ProviderFailedError {
        ProviderFailedError { message }
    }
}

impl fmt::Display for ProviderFailedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderFailedError {}

/// The provider answered a discovery without stating the limits it was
/// asked for: no context window, or no ceilings.
///
/// Nothing failed beneath it, so it has no cause; and nothing is guessed in
/// place of what was not stated, so the next call asks again. The message is
/// the driver's own, and names the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitsUnstatedError {
    message: String,
}

impl LimitsUnstatedError {
    pub fn new(message: String) -> LimitsUnstatedError {
        LimitsUnstatedError { message }
    }
}

impl fmt::Display for LimitsUnstatedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LimitsUnstatedError {}

/// A generation whose prompt and budget are together over its model's
/// window, refused before it is asked for: the server would clip the one or
/// cut off the other, and say neither.
///
/// The window is as small on every attempt, so asking again is wasted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverWindowError {
    message: String,
}

impl OverWindowError {
    /// The failure of a generation asked of `model`, by what was `over`.
    pub fn new(model: &str, over: OverWindow) -> OverWindowError {
        OverWindowError {
            message: worker_messages_errors_over_window(
                &over.prompt_tokens.to_string(),
                &over.max_tokens.to_string(),
                model,
                &over.context_tokens.to_string(),
            ),
        }
    }
}

impl fmt::Display for OverWindowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OverWindowError {}

/// How a call to a model failed.
#[derive(Debug, Clone)]
pub enum InferenceError {
    StructuredRead(StructuredReadError),
    StructuredUnsupported(StructuredUnsupportedError),
    ProviderStatus(ProviderStatusError),
    ProviderWithheld(ProviderWithheldError),
    ProviderUnanswered(ProviderUnansweredError),
    ProviderFailed(ProviderFailedError),
    LimitsUnstated(LimitsUnstatedError),
    OverWindow(OverWindowError),
    ElementSchema(ElementSchemaError),
}

impl fmt::Display for InferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InferenceError::StructuredRead(failure) => failure.fmt(f),
            InferenceError::StructuredUnsupported(failure) => failure.fmt(f),
            InferenceError::ProviderStatus(failure) => failure.fmt(f),
            InferenceError::ProviderWithheld(failure) => failure.fmt(f),
            InferenceError::ProviderUnanswered(failure) => failure.fmt(f),
            InferenceError::ProviderFailed(failure) => failure.fmt(f),
            InferenceError::LimitsUnstated(failure) => failure.fmt(f),
            InferenceError::OverWindow(failure) => failure.fmt(f),
            InferenceError::ElementSchema(failure) => failure.fmt(f),
        }
    }
}

impl std::error::Error for InferenceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            InferenceError::StructuredRead(failure) => failure.source(),
            InferenceError::StructuredUnsupported(failure) => failure.source(),
            InferenceError::ProviderStatus(failure) => failure.source(),
            InferenceError::ProviderWithheld(failure) => failure.source(),
            InferenceError::ProviderUnanswered(failure) => failure.source(),
            InferenceError::ProviderFailed(failure) => failure.source(),
            InferenceError::LimitsUnstated(failure) => failure.source(),
            InferenceError::OverWindow(failure) => failure.source(),
            InferenceError::ElementSchema(failure) => failure.source(),
        }
    }
}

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

impl From<ProviderUnansweredError> for InferenceError {
    fn from(failure: ProviderUnansweredError) -> InferenceError {
        InferenceError::ProviderUnanswered(failure)
    }
}

impl From<ProviderFailedError> for InferenceError {
    fn from(failure: ProviderFailedError) -> InferenceError {
        InferenceError::ProviderFailed(failure)
    }
}

impl From<LimitsUnstatedError> for InferenceError {
    fn from(failure: LimitsUnstatedError) -> InferenceError {
        InferenceError::LimitsUnstated(failure)
    }
}

impl From<OverWindowError> for InferenceError {
    fn from(failure: OverWindowError) -> InferenceError {
        InferenceError::OverWindow(failure)
    }
}

impl From<ElementSchemaError> for InferenceError {
    fn from(failure: ElementSchemaError) -> InferenceError {
        InferenceError::ElementSchema(failure)
    }
}
