//! The record's events.

use xynolog::types::StoredEventResponse;
use xynolog_core::streams::StreamName;

/// The event at `sequence` of `log`, as the record holds it: a resource's
/// names its resource, and a principal's is sent by its principal.
pub fn stored(log: &StreamName, sequence: u64, event_type: &str) -> StoredEventResponse {
    let sender = match log {
        StreamName::Principal(did) => did.as_str(),
        StreamName::Resource(_) | StreamName::Vocabulary => "did:web:example.org:users:someone",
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
    if let StreamName::Resource(id) = log {
        event["resourceId"] = serde_json::Value::from(id.as_str());
    }
    serde_json::from_value(event).expect("a stored event")
}
