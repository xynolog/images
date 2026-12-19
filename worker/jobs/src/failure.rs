//! How a call about a piece of a text fails: what failed, and nothing of
//! how a job that ends of it is reported. The descent into a piece
//! (`chunk_plan`) decides by what failed alone.

use std::fmt;

use serde_json::Value;
use xynolog_inference::error::InferenceError;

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

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::Deterministic(failure) => failure.fmt(f),
            CallError::YieldCollapse(failure) => failure.fmt(f),
            CallError::TimedOut(failure) => failure.fmt(f),
            CallError::Inference(failure) => failure.fmt(f),
        }
    }
}

impl std::error::Error for CallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CallError::Deterministic(failure) => failure.source(),
            CallError::YieldCollapse(failure) => failure.source(),
            CallError::TimedOut(failure) => failure.source(),
            CallError::Inference(failure) => failure.source(),
        }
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
