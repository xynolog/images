//! The lines the Weaver logs that a reader of its output relies on, in the
//! words of Protocol's `definitions/tables/weaver/messages.ml`.
//!
//! Each line is built as a value, by a function named for its row, and
//! written by `Line::write`.

use serde_json::{Value, json};
use xynolog::types::{Fault, FrameRefusal, LogLevel, ResourceId};
use xynolog_logging::Line;

use crate::reconcile::Divergence;

fn line(level: LogLevel, message: &str, fields: Value) -> Line {
    let Value::Object(fields) = fields else {
        unreachable!("a line's facts are an object")
    };
    Line {
        level,
        message: message.to_owned(),
        fields,
    }
}

/// A frame on `channel`, one of the record's, that carries no recorded
/// event: `error` says why it carries none.
pub fn frame_unrecorded(channel: &str, error: &str) -> Line {
    line(
        LogLevel::Error,
        "A frame on a channel of the record is not a recorded event",
        json!({"channel": channel, "error": error}),
    )
}

/// A resource of the catalog the graph holds otherwise than the record says,
/// before it is healed.
pub fn divergent(resource_id: &ResourceId, divergence: Divergence) -> Line {
    line(
        LogLevel::Warn,
        "Reconcile divergence: healing from the record",
        json!({"resourceId": resource_id.as_str(), "reason": divergence.as_str()}),
    )
}

/// A `weave:rebuild` whose payload is not its channel's, by the refusal of
/// its frame.
pub fn rebuild_malformed(refusal: &FrameRefusal) -> Line {
    // A refusal names the way to its fault from the frame, and the line the
    // way from the payload.
    let member = match refusal.member.as_str() {
        "payload" => "",
        member => member.strip_prefix("payload.").unwrap_or(member),
    };
    let fault = Fault {
        member: member.to_owned(),
        reason: refusal.reason,
    };
    line(
        LogLevel::Error,
        "A weave:rebuild that is no rebuild command was passed by",
        json!({"error": fault.to_string()}),
    )
}
