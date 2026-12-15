//! The lines the Smelter logs that a reader of its output relies on, and
//! the words of its refusals.

use serde_json::{Map, Value};
use xynolog::types::{LogLevel, ResourceId, SmeltSettledReason, StoredEventResponse};

use crate::failed::Failed;

/// A line of the log: its level, its message and its facts.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub level: LogLevel,
    pub message: String,
    pub fields: Map<String, Value>,
}

fn nothing() -> Line {
    Line {
        level: LogLevel::Debug,
        message: String::new(),
        fields: Map::new(),
    }
}

pub fn not_indexed(
    resource: &ResourceId,
    reason: SmeltSettledReason,
    media_type: &str,
    checksum: &str,
) -> Line {
    let _ = (resource, reason, media_type, checksum);
    nothing()
}

pub fn content_unread(resource: &ResourceId, error: &dyn std::error::Error) -> Line {
    let _ = (resource, error);
    nothing()
}

pub fn event_failed(resource: &ResourceId, event: &StoredEventResponse, failure: &Failed) -> Line {
    let _ = (resource, event, failure);
    nothing()
}

pub fn rebuild_incomplete(failed: usize, total: usize) -> String {
    let _ = (failed, total);
    String::new()
}
