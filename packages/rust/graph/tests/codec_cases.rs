//! The graph's codecs, held to Protocol's
//! `specs/src/graph/codec-cases.json`.
//!
//! The table is the one every implementation of the codecs runs: what the
//! graph stores of an annotation, a resource, a conversation and a turn, what
//! it reads back and what it refuses are stated there once. A refusal is held to naming the
//! word the table gives (the missing field, or the resource an update tried
//! to move to). Each case has one part, and every part, and every member of
//! each, is named with no `..`: a table that grows or drops a part fails to
//! compile here.
//!
//! No case states a row whose JSON property is text that is no JSON. That one
//! is malformed is held here too, for every property the table gives as JSON.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};
use xynolog::annotations::{body_source, entity_types};
use xynolog::protocol_data::{
    GraphCodecCasesAnnotationRead, GraphCodecCasesAnnotationStored,
    GraphCodecCasesAnnotationUpdated, GraphCodecCasesAnnotationUpdatedRefused,
    GraphCodecCasesCasesItem, GraphCodecCasesConversationStored, GraphCodecCasesRead,
    GraphCodecCasesReadProperties, GraphCodecCasesRefused, GraphCodecCasesResourceRead,
    GraphCodecCasesResourceReadRead, GraphCodecCasesResourceReadRefused,
    GraphCodecCasesResourceStored, GraphCodecCasesResourceStoredRefused, GraphCodecCasesStored,
    GraphCodecCasesTurnStored, GraphCodecCasesUpdated, graph_codec_cases,
};
use xynolog::read_as;
use xynolog::types::{Annotation, ConversationId, ResourceDescriptor, ResourceId, TurnId};
use xynolog_graph::codec::{
    CodecError, decode_annotation, decode_resource, encode_annotation, encode_conversation,
    encode_resource, encode_turn, intended_graph_annotation, updated_annotation,
};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// A value as JSON: a part of the table as it is in the table, or what a
/// codec answers as the wire writes it.
fn written<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("it writes as JSON")
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(object) => object,
        other => panic!("{other} is no object"),
    }
}

fn annotation(given: Value) -> Annotation {
    read_as(given).expect("the table's annotation is one the protocol states")
}

fn resource(given: Value) -> ResourceDescriptor {
    read_as(given).expect("the table's resource is one the protocol states")
}

/// An annotation's row as a store hands it to the codec: every property
/// text.
fn row(properties: &GraphCodecCasesReadProperties) -> BTreeMap<String, String> {
    object(written(properties))
        .into_iter()
        .map(|(property, value)| match value {
            Value::String(text) => (property, text),
            other => panic!("{property} is {other}, where a row holds text"),
        })
        .collect()
}

/// A stored row as the table states one: its plain properties as they are,
/// and each JSON one as the value its text parses to. A serializer is free
/// in its spacing and its key order, and the table holds it to neither.
fn as_stated(
    stored: Map<String, Value>,
    json: &Map<String, Value>,
) -> (Map<String, Value>, Map<String, Value>) {
    let mut plain = Map::new();
    let mut parsed = Map::new();
    for (property, value) in stored {
        if json.contains_key(&property) {
            let Value::String(text) = value else {
                panic!("{property} is stored as JSON, and its value is no text");
            };
            let read = serde_json::from_str(&text).expect("a JSON property's text parses");
            parsed.insert(property, read);
        } else {
            plain.insert(property, value);
        }
    }
    (plain, parsed)
}

/// That a codec refused, naming `word`.
fn refused_naming<T: Debug>(answered: Result<T, CodecError>, word: &str, why: &str) {
    match answered {
        Ok(answered) => panic!("{why}: answered {answered:?}, where it is refused naming {word}"),
        Err(refused) => assert!(
            refused.to_string().contains(word),
            "{why}: refused as \"{refused}\", which does not name {word}"
        ),
    }
}

fn an_annotation_stored(why: &str, given: GraphCodecCasesAnnotationStored) {
    let GraphCodecCasesAnnotationStored {
        annotation: given,
        properties,
        json,
        tags,
        links_to,
        holds,
    } = given;
    let annotation = annotation(given);
    let stored = encode_annotation(&annotation).expect(why);
    let row: Map<String, Value> = stored
        .iter()
        .map(|(property, text)| (property.clone(), Value::from(text.as_str())))
        .collect();
    let json = object(written(&json));
    assert_eq!(
        as_stated(row, &json),
        (object(written(&properties)), json),
        "{why}"
    );
    // The edges a store writes beside the row: one to each tag, as a set, and the link.
    let mut tagged = entity_types(&annotation);
    tagged.sort_unstable();
    let mut stated_tags: Vec<&str> = tags.iter().map(String::as_str).collect();
    stated_tags.sort_unstable();
    assert_eq!(tagged, stated_tags, "{why}");
    let linked = body_source(annotation.body.as_ref()).map(ResourceId::as_str);
    assert_eq!(linked, links_to.as_deref(), "{why}");
    let intended = intended_graph_annotation(&annotation).expect(why);
    assert_eq!(written(&intended), holds, "{why}");
    let read_back = decode_annotation(&stored, &tags).expect(why);
    assert_eq!(written(&read_back), holds, "{why}");
}

fn an_annotation_read(why: &str, given: GraphCodecCasesAnnotationRead) {
    match given {
        GraphCodecCasesAnnotationRead::Read(GraphCodecCasesRead {
            properties,
            tags,
            annotation,
        }) => {
            let read = decode_annotation(&row(&properties), &tags).expect(why);
            assert_eq!(written(&read), annotation, "{why}");
        }
        GraphCodecCasesAnnotationRead::Refused(GraphCodecCasesRefused {
            properties,
            tags,
            refused,
        }) => refused_naming(decode_annotation(&row(&properties), &tags), &refused, why),
    }
}

fn an_annotation_updated(why: &str, given: GraphCodecCasesAnnotationUpdated) {
    match given {
        GraphCodecCasesAnnotationUpdated::Updated(GraphCodecCasesUpdated {
            current,
            updates,
            annotation: left,
        }) => {
            let updated = updated_annotation(&annotation(current), &object(written(&updates)));
            assert_eq!(written(&updated.expect(why)), left, "{why}");
        }
        GraphCodecCasesAnnotationUpdated::Refused(GraphCodecCasesAnnotationUpdatedRefused {
            current,
            updates,
            refused,
        }) => {
            let updated = updated_annotation(&annotation(current), &object(written(&updates)));
            refused_naming(updated, &refused, why);
        }
    }
}

fn a_resource_stored(why: &str, given: GraphCodecCasesResourceStored) {
    match given {
        GraphCodecCasesResourceStored::Stored(GraphCodecCasesStored {
            resource: given,
            properties,
            json,
            holds,
        }) => {
            let stored = encode_resource(&resource(given)).expect(why);
            let json = object(written(&json));
            assert_eq!(
                as_stated(stored.clone(), &json),
                (object(written(&properties)), json),
                "{why}"
            );
            let read_back = decode_resource(&stored).expect(why);
            assert_eq!(written(&read_back), holds, "{why}");
        }
        GraphCodecCasesResourceStored::Refused(GraphCodecCasesResourceStoredRefused {
            resource: given,
            refused,
        }) => refused_naming(encode_resource(&resource(given)), &refused, why),
    }
}

fn a_resource_read(why: &str, given: GraphCodecCasesResourceRead) {
    match given {
        GraphCodecCasesResourceRead::Read(GraphCodecCasesResourceReadRead {
            properties,
            resource,
        }) => {
            let read = decode_resource(&object(written(&properties))).expect(why);
            assert_eq!(written(&read), resource, "{why}");
        }
        GraphCodecCasesResourceRead::Refused(GraphCodecCasesResourceReadRefused {
            properties,
            refused,
        }) => refused_naming(
            decode_resource(&object(written(&properties))),
            &refused,
            why,
        ),
    }
}

fn a_conversation_stored(why: &str, given: GraphCodecCasesConversationStored) {
    let GraphCodecCasesConversationStored {
        conversation_id,
        began,
        properties,
    } = given;
    let id = ConversationId::new(conversation_id).expect("the table's id is one");
    assert_eq!(
        written(&encode_conversation(&id, &began)),
        written(&properties),
        "{why}"
    );
}

fn a_turn_stored(why: &str, given: GraphCodecCasesTurnStored) {
    let GraphCodecCasesTurnStored {
        conversation_id,
        turn_id,
        properties,
    } = given;
    let conversation_id = ConversationId::new(conversation_id).expect("the table's id is one");
    let turn_id = TurnId::new(turn_id).expect("the table's id is one");
    assert_eq!(
        written(&encode_turn(&conversation_id, &turn_id)),
        written(&properties),
        "{why}"
    );
}

#[test]
fn every_case_of_the_codec_table_is_answered_as_it_states() {
    let table = graph_codec_cases(&protocol()).expect("the codec table reads as its type");
    let mut parts = BTreeSet::new();
    for case in table.cases {
        let GraphCodecCasesCasesItem {
            why,
            annotation_stored,
            annotation_read,
            annotation_updated,
            resource_stored,
            resource_read,
            conversation_stored,
            turn_stored,
        } = case;
        let mut held = Vec::new();
        if let Some(given) = annotation_stored {
            held.push("annotationStored");
            an_annotation_stored(&why, given);
        }
        if let Some(given) = annotation_read {
            held.push("annotationRead");
            an_annotation_read(&why, given);
        }
        if let Some(given) = annotation_updated {
            held.push("annotationUpdated");
            an_annotation_updated(&why, given);
        }
        if let Some(given) = resource_stored {
            held.push("resourceStored");
            a_resource_stored(&why, given);
        }
        if let Some(given) = resource_read {
            held.push("resourceRead");
            a_resource_read(&why, given);
        }
        if let Some(given) = conversation_stored {
            held.push("conversationStored");
            a_conversation_stored(&why, given);
        }
        if let Some(given) = turn_stored {
            held.push("turnStored");
            a_turn_stored(&why, given);
        }
        assert_eq!(
            held.len(),
            1,
            "{why}: a case has one part, and has {held:?}"
        );
        parts.extend(held);
    }
    let every = BTreeSet::from([
        "annotationStored",
        "annotationRead",
        "annotationUpdated",
        "resourceStored",
        "resourceRead",
        "conversationStored",
        "turnStored",
    ]);
    assert_eq!(
        parts, every,
        "a part the table states no case of runs nothing here"
    );
}

#[test]
fn a_row_that_holds_under_a_json_property_text_that_is_no_json_is_malformed() {
    let table = graph_codec_cases(&protocol()).expect("the codec table reads as its type");
    let mut broken = BTreeSet::new();
    for case in table.cases {
        let Some(given) = case.annotation_stored else {
            continue;
        };
        let row = encode_annotation(&annotation(given.annotation)).expect(&case.why);
        for (property, _) in object(written(&given.json)) {
            let mut cut_short = row.clone();
            cut_short.insert(property.clone(), "{\"@type\": ".to_owned());
            let read = decode_annotation(&cut_short, &given.tags);
            assert!(
                matches!(read, Err(CodecError::Malformed { .. })),
                "{property}: {read:?}"
            );
            broken.insert(property);
        }
    }
    assert!(
        broken.contains("generator") && broken.contains("instrument"),
        "the table stores no annotation that says who made it and what with: {broken:?}"
    );
}
