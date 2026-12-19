//! The words of the Smelter's refusals and of the lines it logs that a
//! reader of its output relies on, held to Protocol's
//! `specs/src/smelter/messages.json`.
//!
//! Each row is built by the Smelter from facts made up here, and compared
//! with the row's own form filled with those facts: its level, its message
//! word for word, each field the row states, and each fact it carries. A row
//! the Smelter has no line for fails, by its name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use xynolog::protocol_data::smelter_messages;
use xynolog::types::{ResourceId, SmeltSettledReason, StoredEventResponse};
use xynolog_logging::Line;
use xynolog_smelter_follow::failed::Failed;
use xynolog_smelter_follow::said;
use xynolog_vectors::embedding::{EmbeddingError, ProviderError, SliceRef};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

/// A form of the table, each `{name}` in it filled from `facts`. A name the
/// facts do not have fails.
fn filled(form: &str, facts: &BTreeMap<&str, String>) -> String {
    let mut text = String::new();
    let mut rest = form;
    while let Some(open) = rest.find('{') {
        text.push_str(&rest[..open]);
        let close = rest[open..]
            .find('}')
            .unwrap_or_else(|| panic!("{form} opens a name it does not close"));
        let name = &rest[open + 1..open + close];
        let fact = facts
            .get(name)
            .unwrap_or_else(|| panic!("{form} names {name}, which no fact here fills"));
        text.push_str(fact);
        rest = &rest[open + close + 1..];
    }
    text.push_str(rest);
    text
}

const RESOURCE: &str = "res-1";
const MEDIA_TYPE: &str = "application/pdf";
const CHECKSUM: &str = "5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f";
const MODEL: &str = "nomic-embed-text";

/// An event of `res-1`'s log, as the record answers one.
fn event() -> StoredEventResponse {
    serde_json::from_value(json!({
        "id": "8f0e3c56-5a07-4b8e-9b38-0d1c1e2f3a4b",
        "type": "mark:added",
        "timestamp": "2026-12-15T10:00:00.000Z",
        "userId": "did:web:example.org:users:alice",
        "resourceId": RESOURCE,
        "version": 1,
        "payload": {},
        "metadata": {"sequenceNumber": 7}
    }))
    .expect("an event of the record is read as its type")
}

/// A provider's refusal of the second request of a batch.
fn refused_by_the_provider() -> Failed {
    Failed::Embedding(EmbeddingError::Provider(ProviderError {
        provider: "ollama",
        status: Some(500),
        reached: true,
        model: MODEL.to_owned(),
        body: "the model is not loaded".to_owned(),
        slice: Some(SliceRef {
            index: 1,
            start: 32,
            end: 40,
        }),
    }))
}

/// Bytes that could not be read.
#[derive(Debug)]
struct Unread;

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the Archivist answered 503")
    }
}

impl std::error::Error for Unread {}

#[test]
fn each_line_the_table_states_is_logged_at_its_level_in_its_words_with_its_facts() {
    let table =
        smelter_messages(&protocol()).expect("the Smelter's messages are read as their type");
    assert!(
        !table.logged.is_empty(),
        "the table states no line: a gate that runs nothing passes on silence"
    );
    let resource = ResourceId::new(RESOURCE).expect("a resource's id");
    let reason = SmeltSettledReason::NoTextLayer;
    let facts = BTreeMap::from([
        ("resourceId", RESOURCE.to_owned()),
        ("reason", reason.as_str().to_owned()),
        ("mediaType", MEDIA_TYPE.to_owned()),
        ("checksum", CHECKSUM.to_owned()),
        ("provider", "ollama".to_owned()),
        ("model", MODEL.to_owned()),
        ("status", "500".to_owned()),
    ]);
    for row in &table.logged {
        let name = &row.name;
        let line: Line = match name.as_str() {
            "not-indexed" => said::not_indexed(&resource, reason, MEDIA_TYPE, CHECKSUM),
            "content-unread" => said::content_unread(&resource, &Unread),
            "event-failed" => said::event_failed(&resource, &event(), &refused_by_the_provider()),
            other => panic!("the Smelter logs no line for the table's {other}"),
        };
        assert_eq!(line.level, row.level, "{name}: the level");
        assert_eq!(line.message, row.message, "{name}: the message");
        for (field, form) in &row.fields {
            assert_eq!(
                line.fields.get(field),
                Some(&Value::String(filled(form, &facts))),
                "{name}: the field {field}"
            );
        }
        for carried in &row.carries {
            assert!(
                line.fields.contains_key(carried),
                "{name}: the line does not carry {carried}"
            );
        }
    }
}

#[test]
fn each_refusal_the_table_states_is_said_in_its_words() {
    let table =
        smelter_messages(&protocol()).expect("the Smelter's messages are read as their type");
    assert!(
        !table.refusals.is_empty(),
        "the table states no refusal: a gate that runs nothing passes on silence"
    );
    for row in &table.refusals {
        let said = match row.name.as_str() {
            "rebuild-incomplete" => said::rebuild_incomplete(2, 5),
            other => panic!("the Smelter says no refusal for the table's {other}"),
        };
        let facts = BTreeMap::from([("failed", "2".to_owned()), ("total", "5".to_owned())]);
        assert_eq!(said, filled(&row.message, &facts), "{}", row.name);
    }
}
