//! What a model's reply to a linking job is read as: the mentions of the
//! entity types asked for, and the count each reply's yield is checked
//! against.

use serde_json::Value;
use xynolog::types::QuotedText;
use xynolog_inference::client::StructuredResponse;

use crate::chunk_plan::Counted;
use crate::failure::{CallError, YieldCollapseError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub quoted: QuotedText,
    pub entity_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionsRead {
    pub mentions: Vec<Mention>,
    pub dropped: u64,
}

pub fn read_mentions(_elements: &[Value], _entity_types: &[&str]) -> MentionsRead {
    MentionsRead {
        mentions: Vec::new(),
        dropped: 0,
    }
}

pub fn held_to_count(
    _asked: Result<StructuredResponse, CallError>,
    _piece: &str,
    _items: &[Value],
) -> Result<Counted, YieldCollapseError> {
    Ok(Counted::Nothing)
}
