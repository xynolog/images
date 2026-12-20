//! How a job's work fails, and what is reported of it. A call about a piece
//! of a text fails with a [`CallError`], which says what failed and nothing
//! of how a job that ends of it is reported: the descent into a piece
//! (`chunk_plan`) decides by what failed alone. What ends the job is a
//! [`WorkError`], which says the class and the words `job:fail` carries.
//!
//! A failure is classed here, where it is still typed. By the time the
//! gateway has it, it is text.

use std::fmt;

use serde_json::Value;
use tokio::task::JoinError;
use xynolog::errors::{SpanRefusal, XynologError};
use xynolog::retry::{JOB, RetryFacts};
use xynolog::service_texts::worker_messages_errors_not_settled;
use xynolog::types::{FailureClass, InvalidIdentifier, ResourceId};
use xynolog_inference::error::InferenceError;
use xynolog_logging::chain;
use xynolog_worker_typst::CompilerFailed;

use crate::generation::{MAX_COMPILE_REPAIRS, MAX_OUTPUT_BYTES};
use crate::inference_call::InferenceTimeoutError;

/// A failure the worker knows cannot succeed on a second identical attempt.
///
/// It is made where the work itself is judged, and not the transport: a
/// reply cut off despite the budget worked out for it, a window that leaves
/// a text no room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeterministicJobError {
    message: String,
}

impl DeterministicJobError {
    pub fn new(message: String) -> DeterministicJobError {
        DeterministicJobError { message }
    }
}

impl fmt::Display for DeterministicJobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DeterministicJobError {}

/// What a piece kept at the size floor found, against what a count of the
/// same piece reported: the facts, and no judgement of them. `piece_chars`
/// is the piece's length in code points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnderReportedPiece {
    pub found: u64,
    pub counted: u64,
    pub piece_chars: u64,
}

/// A reply that read cleanly and found a fraction of what a count of the
/// same piece says is there.
///
/// The same piece asked again gives the same under-report, so asking again
/// is spent for nothing, and a smaller piece is what can fix it. Where the
/// piece cannot be cut smaller it is not asked again: `salvage`, what the
/// reply did find, is kept, and `verdict` is reported beside it. Both ride
/// on the failure because whoever raises it cannot know whether a smaller
/// piece is still possible.
#[derive(Debug, Clone, PartialEq)]
pub struct YieldCollapseError {
    message: String,
    pub salvage: Vec<Value>,
    pub verdict: UnderReportedPiece,
}

impl YieldCollapseError {
    pub fn new(
        message: String,
        salvage: Vec<Value>,
        verdict: UnderReportedPiece,
    ) -> YieldCollapseError {
        YieldCollapseError {
            message,
            salvage,
            verdict,
        }
    }
}

impl fmt::Display for YieldCollapseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for YieldCollapseError {}

/// How a call about a piece failed: by what the worker made of its reply,
/// by its bound, or as the client says.
#[derive(Debug, Clone)]
pub enum CallError {
    Deterministic(DeterministicJobError),
    YieldCollapse(YieldCollapseError),
    TimedOut(InferenceTimeoutError),
    Inference(InferenceError),
}

impl CallError {
    /// The failure itself, which a `CallError` is read as: it adds no words
    /// and no link to the chain of causes.
    fn failure(&self) -> &(dyn std::error::Error + 'static) {
        match self {
            CallError::Deterministic(failure) => failure,
            CallError::YieldCollapse(failure) => failure,
            CallError::TimedOut(failure) => failure,
            CallError::Inference(failure) => failure,
        }
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.failure(), f)
    }
}

impl std::error::Error for CallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.failure().source()
    }
}

impl From<DeterministicJobError> for CallError {
    fn from(failure: DeterministicJobError) -> CallError {
        CallError::Deterministic(failure)
    }
}

impl From<YieldCollapseError> for CallError {
    fn from(failure: YieldCollapseError) -> CallError {
        CallError::YieldCollapse(failure)
    }
}

impl From<InferenceTimeoutError> for CallError {
    fn from(failure: InferenceTimeoutError) -> CallError {
        CallError::TimedOut(failure)
    }
}

impl From<InferenceError> for CallError {
    fn from(failure: InferenceError) -> CallError {
        CallError::Inference(failure)
    }
}

/// The Smelter has not settled the resource's text: the work is not ready,
/// and a later attempt may find it so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextNotSettled {
    pub resource_id: ResourceId,
}

impl fmt::Display for TextNotSettled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&worker_messages_errors_not_settled(
            self.resource_id.as_str(),
        ))
    }
}

impl std::error::Error for TextNotSettled {}

/// A tagging job names a category its schema does not have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownCategory {
    pub category: String,
    pub schema_id: String,
}

impl fmt::Display for UnknownCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Invalid category \"{}\" for schema {}",
            self.category, self.schema_id
        )
    }
}

impl std::error::Error for UnknownCategory {}

/// What a model wrote could not be made into what a `yield` job uploads. `said`
/// is what the compiler said of the last source it was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerationFailed {
    /// The source was cut off at the length asked for, and what there is of it
    /// does not compile.
    CutOff { max_tokens: u64, said: String },
    /// No source the model wrote compiles, its repairs among them.
    Uncompiled { said: String },
    /// The text or the PDF is over what a generation may weigh.
    OverBudget { bytes: usize },
}

impl fmt::Display for GenerationFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GenerationFailed::CutOff { max_tokens, said } => write!(
                f,
                "Generation stopped at the maxTokens ceiling ({max_tokens} tokens) and the cut-off Typst source does not \
                 compile — repair cannot help; raise maxTokens. Compile error: {said}"
            ),
            GenerationFailed::Uncompiled { said } => write!(
                f,
                "Typst compilation failed after {MAX_COMPILE_REPAIRS} repair attempts: {said}"
            ),
            GenerationFailed::OverBudget { bytes } => write!(
                f,
                "Generated artifact exceeds the output byte budget: {bytes} bytes > {MAX_OUTPUT_BYTES}. Refusing a \
                 runaway generation."
            ),
        }
    }
}

impl std::error::Error for GenerationFailed {}

/// What ended a job's work.
#[derive(Debug)]
pub enum WorkError {
    /// The job is one no attempt could do: its resource has nothing to read
    /// it by, or it states something the worker does not do.
    Refused(DeterministicJobError),
    /// There is no text yet to do the job over.
    NotSettled(TextNotSettled),
    /// The job names a category that is none.
    UnknownCategory(UnknownCategory),
    /// The SDK builds no annotation of a span the job found.
    Span(SpanRefusal),
    /// What the worker, or the client it asked, says of a call to a model.
    Call(CallError),
    /// What the SDK says of the gateway: a request it refused, or one nothing
    /// answered.
    Gateway(XynologError),
    /// The job's context has a graph that names, where a resource is to be,
    /// what is no resource's id.
    Graph(InvalidIdentifier),
    /// Nothing could be made of what the model wrote.
    Generation(GenerationFailed),
    /// The program a PDF is compiled with could not be run, or failed in a way
    /// no source is at fault for.
    Compiler(CompilerFailed),
    /// The job's own task ended before the work did: torn down by the worker
    /// that started it, or panicked.
    Task(JoinError),
}

impl WorkError {
    /// The failure itself, which a `WorkError` is read as: it adds no words
    /// and no link to the chain of causes.
    fn failure(&self) -> &(dyn std::error::Error + 'static) {
        match self {
            WorkError::Refused(failure) => failure,
            WorkError::NotSettled(failure) => failure,
            WorkError::UnknownCategory(failure) => failure,
            WorkError::Span(failure) => failure,
            WorkError::Call(failure) => failure,
            WorkError::Gateway(failure) => failure,
            WorkError::Graph(failure) => failure,
            WorkError::Generation(failure) => failure,
            WorkError::Compiler(failure) => failure,
            WorkError::Task(failure) => failure,
        }
    }

    /// The class the failure is reported in on `job:fail`, or `None` where it
    /// is not classified. Protocol's `specs/src/worker/failure-class-cases.json`
    /// holds the rule.
    ///
    /// A deterministic failure is not retried, and neither is an answer the
    /// provider withheld: the second attempt of the same request ends as the
    /// first did. Only a failure known to be one of the two is called so.
    /// Calling a transient failure either one halves reliability, where the
    /// reverse costs one wasted attempt, so whatever is not recognized is left
    /// unclassified, and is retried.
    pub fn class(&self) -> Option<FailureClass> {
        match self {
            // The job's context is the same at each attempt, and so is its graph.
            WorkError::Refused(_)
            | WorkError::Graph(_)
            | WorkError::Call(CallError::Deterministic(_) | CallError::YieldCollapse(_)) => {
                Some(FailureClass::Deterministic)
            }
            WorkError::NotSettled(_)
            | WorkError::UnknownCategory(_)
            | WorkError::Span(_)
            | WorkError::Generation(_)
            | WorkError::Compiler(_) => None,
            WorkError::Call(CallError::TimedOut(_)) => Some(FailureClass::Transient),
            WorkError::Call(CallError::Inference(failure)) => class_of_a_client_s(failure),
            WorkError::Gateway(failure) => failure.status().and_then(class_of_a_status),
            // Torn down, nothing of the work was judged. A panic is no failure this rule knows.
            WorkError::Task(ended) => ended.is_cancelled().then_some(FailureClass::Transient),
        }
    }

    /// The failure as text, for whoever reads of it: its own words, and those
    /// of each failure beneath it. What a provider's connection said of its
    /// end is in the source alone, and is lost where only the failure itself
    /// is written.
    pub fn words(&self) -> String {
        chain(self)
    }
}

impl From<CallError> for WorkError {
    fn from(failure: CallError) -> WorkError {
        WorkError::Call(failure)
    }
}

impl From<XynologError> for WorkError {
    fn from(failure: XynologError) -> WorkError {
        WorkError::Gateway(failure)
    }
}

impl From<InvalidIdentifier> for WorkError {
    fn from(failure: InvalidIdentifier) -> WorkError {
        WorkError::Graph(failure)
    }
}

impl From<GenerationFailed> for WorkError {
    fn from(failure: GenerationFailed) -> WorkError {
        WorkError::Generation(failure)
    }
}

impl From<CompilerFailed> for WorkError {
    fn from(failure: CompilerFailed) -> WorkError {
        WorkError::Compiler(failure)
    }
}

impl From<SpanRefusal> for WorkError {
    fn from(failure: SpanRefusal) -> WorkError {
        WorkError::Span(failure)
    }
}

/// The class of what a client says of a call to its model.
fn class_of_a_client_s(failure: &InferenceError) -> Option<FailureClass> {
    match failure {
        // Refused with no request made: no attempt changes what is known of the model, or how large its window is.
        InferenceError::StructuredUnsupported(_) | InferenceError::OverWindow(_) => {
            Some(FailureClass::Deterministic)
        }
        // Only `max_tokens` says the reply was cut off, and the same text is cut off the same way again. Any other
        // unreadable reply is not called transient: a resumed unit cuts the piece again at another size, so the next
        // attempt reads other input, which is neither a passing fault nor the same request.
        InferenceError::StructuredRead(unread) => {
            (unread.stop_reason == "max_tokens").then_some(FailureClass::Deterministic)
        }
        InferenceError::ProviderWithheld(_) => Some(FailureClass::Withheld),
        InferenceError::ProviderStatus(refused) => class_of_a_status(refused.status),
        InferenceError::ProviderUnanswered(_)
        | InferenceError::ProviderFailed(_)
        | InferenceError::LimitsUnstated(_)
        | InferenceError::ElementSchema(_) => None,
    }
}

/// The class of a request answered with `status`. Which statuses are worth
/// another attempt is the SDK's job rule's to say. Any other of 400 or more is
/// a request that was refused, and is refused again unchanged.
fn class_of_a_status(status: u16) -> Option<FailureClass> {
    let answered = RetryFacts {
        status: Some(status),
        method: None,
        keyed: false,
        code: None,
    };
    if JOB.retryable(&answered) {
        Some(FailureClass::Transient)
    } else if status >= 400 {
        Some(FailureClass::Deterministic)
    } else {
        None
    }
}

impl fmt::Display for WorkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.failure(), f)
    }
}

impl std::error::Error for WorkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.failure().source()
    }
}
