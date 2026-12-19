//! The words of the lines the Weaver logs that a reader of its output relies
//! on, held to Protocol's `specs/src/weaver/messages.json`.
//!
//! Each row is built by the Weaver from facts made up here, and compared with
//! the row's own form filled with those facts: its level, its message word
//! for word, each field the row states, and each fact it carries. A row the
//! Weaver has no line for fails, by its name. The table's other rows, the
//! refusals to start, are the binary's to say.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use xynolog::bus::heard;
use xynolog::channels::{Channel, WeaveRebuild};
use xynolog::protocol_data::weaver_messages;
use xynolog::transport::Frame;
use xynolog::types::{BusFrame, FrameRefusal, ResourceId};
use xynolog_logging::Line;
use xynolog_weaver_follow::reconcile::Divergence;
use xynolog_weaver_follow::said;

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
const CHANNEL: &str = "mark:added";

/// The refusal of a `weave:rebuild` that names its resource by a number.
fn malformed() -> FrameRefusal {
    let payload = Map::from_iter([("resourceId".to_owned(), json!(7))]);
    let frame = Frame {
        bus_frame: BusFrame::new(WeaveRebuild::NAME, payload),
        trace: None,
        stream_id: None,
    };
    heard::<WeaveRebuild>(Ok(frame))
        .expect("a frame on its own channel is read as one")
        .expect_err("a resource is named by a text")
}

#[test]
fn each_line_the_table_states_is_logged_at_its_level_in_its_words_with_its_facts() {
    let table = weaver_messages(&protocol()).expect("the Weaver's messages are read as their type");
    assert!(
        !table.logged.is_empty(),
        "the table states no line: a gate that runs nothing passes on silence"
    );
    let resource = ResourceId::new(RESOURCE).expect("a resource's id");
    let divergent = |divergence| said::divergent(&resource, divergence);
    let refusal = malformed();
    // A refusal names its fault by the way from the frame, and the line by the way from the payload.
    assert_eq!(refusal.member, "payload.resourceId");
    let fault = xynolog::types::Fault {
        member: "resourceId".to_owned(),
        reason: refusal.reason,
    };
    let facts = BTreeMap::from([
        ("resourceId", RESOURCE.to_owned()),
        ("channel", CHANNEL.to_owned()),
        ("fault", fault.to_string()),
    ]);
    for row in &table.logged {
        let name = &row.name;
        let line: Line = match name.as_str() {
            "frame-unrecorded" => said::frame_unrecorded(CHANNEL, "it has no `metadata`"),
            "divergent-missing-node" => divergent(Divergence::MissingNode),
            "divergent-archived-mismatch" => divergent(Divergence::ArchivedMismatch),
            "divergent-entity-types-mismatch" => divergent(Divergence::EntityTypesMismatch),
            "divergent-annotation-set-mismatch" => divergent(Divergence::AnnotationSetMismatch),
            "divergent-annotation-creator-unrecorded" => {
                divergent(Divergence::AnnotationCreatorUnrecorded)
            }
            "divergent-annotation-content-mismatch" => {
                divergent(Divergence::AnnotationContentMismatch)
            }
            "rebuild-malformed" => said::rebuild_malformed(&refusal),
            other => panic!("the Weaver logs no line for the table's {other}"),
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
