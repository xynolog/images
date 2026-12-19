//! The pieces of a text a unit asks its model about: the budget a unit opens
//! with, the walk over the text, and the descent into a piece whose reply
//! failed.

use serde_json::Value;
use tokio::sync::watch;
use xynolog::types::{KbDid, UnitCursor};
use xynolog_inference::client::{Limits, TokenUsage};

use crate::chunk_size::{CallOutcome, SizingBounds};
use crate::failure::{CallError, DeterministicJobError, UnderReportedPiece};
use crate::telemetry::DetectionLabel;

pub fn assert_not_truncated(
    _stop_reason: &str,
    _label: &str,
    _at: u64,
    _total_chars: u64,
    _output_budget: u64,
) -> Result<(), DeterministicJobError> {
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectionBudget {
    pub size: u64,
    pub overlap: u64,
    pub bounds: SizingBounds,
}

pub fn derive_detection_budget(
    _limits: &Limits,
    _scaffold_tokens: usize,
    _types_per_call: usize,
) -> Result<DetectionBudget, DeterministicJobError> {
    Ok(DetectionBudget {
        size: 0,
        overlap: 0,
        bounds: SizingBounds {
            floor: 0,
            ceiling: 0,
            output_budget: 0,
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkCursor {
    pub next: u64,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdaptiveChunk {
    pub piece: String,
    pub size: u64,
    pub at: u64,
    pub next: u64,
    pub total_chars: u64,
}

/// A walk over a text in pieces, each cut only after the one before has
/// answered.
#[derive(Debug, Clone, Copy)]
pub struct ChunkWalk<'a> {
    pub text: &'a str,
    pub budget: &'a DetectionBudget,
    pub cancelled: &'a watch::Receiver<bool>,
}

impl ChunkWalk<'_> {
    pub fn first(&self, _resume: Option<&UnitCursor>) -> Option<AdaptiveChunk> {
        None
    }

    pub fn after(&self, _last: &AdaptiveChunk, _outcome: &CallOutcome) -> Option<AdaptiveChunk> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counted {
    Mentions(u64),
    Nothing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChunkCallResult {
    pub items: Vec<Value>,
    pub usage: Option<TokenUsage>,
    pub counted: Option<Counted>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubdividedCall {
    pub items: Vec<Value>,
    pub outcome: CallOutcome,
}

pub async fn call_chunk_subdividing<Answering>(
    _kb: &KbDid,
    _label: DetectionLabel,
    _chunk: &str,
    _overlap: u64,
    _call: impl FnMut(String) -> Answering,
    _on_under_report: impl FnMut(UnderReportedPiece),
    _on_counted: impl FnMut(Counted),
) -> Result<SubdividedCall, CallError>
where
    Answering: Future<Output = Result<ChunkCallResult, CallError>>,
{
    Ok(SubdividedCall {
        items: Vec::new(),
        outcome: CallOutcome {
            recovered: None,
            output_tokens: None,
        },
    })
}
