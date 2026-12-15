//! The record's events.

use xynolog::types::StoredEventResponse;
use xynolog_service::follower::SYSTEM;

/// The event at `sequence` of `log`, as the record holds it. `__system__`'s
/// events name no resource.
pub fn stored(log: &str, sequence: u64, event_type: &str) -> StoredEventResponse {
    let mut event = serde_json::json!({
        "id": format!("{log}-{sequence}"),
        "type": event_type,
        "timestamp": "2026-10-21T00:00:00Z",
        "userId": "did:web:example.org:users:someone",
        "version": 1,
        "payload": {},
        "metadata": {"sequenceNumber": sequence},
    });
    if log != SYSTEM {
        event["resourceId"] = serde_json::Value::from(log);
    }
    serde_json::from_value(event).expect("a stored event")
}
