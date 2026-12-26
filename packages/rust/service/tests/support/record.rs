//! The record's events.

use xynolog::types::StoredEventResponse;
use xynolog_core::streams::StreamName;

/// The event at `sequence` of `log`, as the record holds it: a resource's
/// names its resource, a principal's is sent by its principal, and a
/// conversation's payload names its conversation.
pub fn stored(log: &StreamName, sequence: u64, event_type: &str) -> StoredEventResponse {
    let sender = match log {
        StreamName::Principal(did) => did.as_str(),
        StreamName::Resource(_) | StreamName::Vocabulary | StreamName::Conversation(_) => {
            "did:web:example.org:users:someone"
        }
    };
    let mut event = serde_json::json!({
        "id": format!("{log}-{sequence}"),
        "type": event_type,
        "timestamp": "2026-10-21T00:00:00Z",
        "userId": sender,
        "version": 1,
        "payload": {},
        "metadata": {"sequenceNumber": sequence},
    });
    match log {
        StreamName::Resource(id) => event["resourceId"] = id.as_str().into(),
        StreamName::Conversation(id) => event["payload"]["conversationId"] = id.as_str().into(),
        StreamName::Vocabulary | StreamName::Principal(_) => {}
    }
    serde_json::from_value(event).expect("a stored event")
}
