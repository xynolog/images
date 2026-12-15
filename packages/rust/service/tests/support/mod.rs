//! What the tests of the follower share: the record's events, and a
//! directory of a test's own for its cursors.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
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

/// A directory of the test's own.
pub fn directory() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "xynolog-service-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).expect("a temporary directory");
    directory
}
