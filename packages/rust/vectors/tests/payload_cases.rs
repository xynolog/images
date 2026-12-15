//! What a point of the index is, held to Protocol's
//! `specs/src/vectors/payload-cases.json` with no store.
//!
//! The table is the one every implementation of the stores runs. Here
//! `xynolog_vectors::payload` alone is held to all of it: the id a point is
//! kept under and its payload, whole, for each point a stored case states, in
//! the chunks' order; the stamp read from a payload, a resource's and an
//! annotation's; and the result read from one. Of the point that remembers a
//! decline, the id alone is held here: its payload is built by the store
//! that keeps a decline as a point, and so are the collections' names, which
//! the drivers' tests hold. Of the names, here is held what the table says
//! of them as a whole: no two knowledge bases share one.
//!
//! Each case is matched by its kind with no arm for a kind not named: a
//! table that grows a kind fails to compile here.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value, json};
use xynolog::protocol_data::{
    VectorsPayloadCasesCasesItem as Case, VectorsPayloadCasesMotivation, vectors_payload_cases,
};
use xynolog::types::{AnnotationId, Motivation, ResourceId};
use xynolog_vectors::payload::{
    ANNOTATION_STAMP_MEMBERS, annotation_key, annotation_of, annotation_payload,
    annotation_stamp_of, chunk_key, chunk_payload, qdrant_id, resource_of, result_of, stamp_of,
};
use xynolog_vectors::store::{
    AnnotationPayload, AnnotationStamp, EmbeddingChunk, ResourceStamp, VectorSearchResult,
};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// What the table states, as the JSON object it is in the table.
fn stated<T: Serialize>(stated: &T) -> Map<String, Value> {
    match serde_json::to_value(stated).expect("a table's part writes as JSON") {
        Value::Object(object) => object,
        other => panic!("{other} is no object"),
    }
}

fn resource(id: &str) -> ResourceId {
    ResourceId::new(id).expect("the table names resources by their ids")
}

fn motivation(stated: VectorsPayloadCasesMotivation) -> Motivation {
    serde_json::from_value(json!(stated.as_str())).expect("the table's motivations are the SDK's")
}

/// A result as the table states one, score and all.
fn written_result(found: &VectorSearchResult) -> Value {
    let mut written = Map::new();
    written.insert("score".into(), json!(found.score));
    written.insert("resourceId".into(), json!(found.resource_id.as_str()));
    written.insert("text".into(), json!(found.text));
    if let Some(annotation_id) = &found.annotation_id {
        written.insert("annotationId".into(), json!(annotation_id.as_str()));
    }
    if let Some(entity_types) = &found.entity_types {
        written.insert("entityTypes".into(), json!(entity_types));
    }
    if found.machine_read {
        written.insert("machineRead".into(), json!(true));
    }
    Value::Object(written)
}

/// A stamp as the table states one: no checksum and no media type where
/// there is none, and the mark only where it is set.
fn written_stamp(stamp: &ResourceStamp) -> Value {
    let mut written = Map::new();
    written.insert("entityTypes".into(), json!(stamp.entity_types));
    if let Some(checksum) = &stamp.content_checksum {
        written.insert("contentChecksum".into(), json!(checksum));
    }
    if let Some(media_type) = &stamp.media_type {
        written.insert("mediaType".into(), json!(media_type));
    }
    if stamp.machine_read {
        written.insert("machineRead".into(), json!(true));
    }
    Value::Object(written)
}

/// An annotation's stamp as the table states one: no resource where its
/// point names none.
fn written_annotation_stamp(stamp: &AnnotationStamp) -> Value {
    let mut written = Map::new();
    written.insert("entityTypes".into(), json!(stamp.entity_types));
    if let Some(resource_id) = &stamp.resource_id {
        written.insert("resourceId".into(), json!(resource_id.as_str()));
    }
    Value::Object(written)
}

/// The result read from a payload at a score, as the table states one.
fn read_result(payload: &Map<String, Value>, score: f64) -> Value {
    written_result(&result_of(payload, score).expect("a stored point's payload reads as a result"))
}

#[test]
fn every_case_of_the_payload_table_is_answered_as_it_states() {
    let table = vectors_payload_cases(&protocol()).expect("the payload table reads as its type");
    let mut kinds = BTreeSet::new();
    let mut kbs = Vec::new();
    let mut names = Vec::new();
    for case in table.cases {
        match case {
            Case::ResourceStored(case) => {
                kinds.insert("resourceStored");
                let why = case.why;
                let given = case.resource_stored;
                let resource_id = resource(&given.resource_id);
                assert_eq!(given.chunks.len(), given.points.len(), "{why}");
                // One point for each chunk, in the chunks' order.
                for (chunk, point) in given.chunks.iter().zip(&given.points) {
                    let chunk = EmbeddingChunk {
                        chunk_index: u32::try_from(chunk.index).expect("a chunk's index is a u32"),
                        text: chunk.text.clone(),
                        embedding: chunk.embedding.clone(),
                    };
                    let payload = chunk_payload(
                        &resource_id,
                        &chunk,
                        &given.content_checksum,
                        &given.media_type,
                        &given.entity_types,
                        given.machine_read == Some(true),
                    );
                    let key = chunk_key(&resource_id, chunk.chunk_index);
                    assert_eq!(qdrant_id(&key), point.qdrant_id, "{why}");
                    assert_eq!(payload, stated(&point.payload), "{why}");
                    assert_eq!(
                        resource_of(&payload),
                        Ok(Some(resource_id.clone())),
                        "{why}"
                    );
                    assert_eq!(annotation_of(&payload), Ok(None), "{why}");
                    let stamp = written_stamp(&stamp_of(&payload));
                    assert_eq!(stamp, Value::Object(stated(&given.stamp)), "{why}");
                    // A search by a point's own embedding scores it 1, the score the table states of every stored point.
                    let result = Value::Object(stated(&point.result));
                    assert_eq!(read_result(&payload, 1.0), result, "{why}");
                }
            }
            Case::AnnotationStored(case) => {
                kinds.insert("annotationStored");
                let why = case.why;
                let given = case.annotation_stored;
                let annotated = AnnotationPayload {
                    annotation_id: AnnotationId::new(&given.annotation_id)
                        .expect("the table names annotations by their ids"),
                    resource_id: resource(&given.resource_id),
                    motivation: motivation(given.motivation),
                    entity_types: given.entity_types.clone(),
                    exact_text: given.text.clone(),
                    machine_read: given.machine_read == Some(true),
                };
                let payload = annotation_payload(&annotated);
                let key = annotation_key(&annotated.annotation_id);
                assert_eq!(qdrant_id(&key), given.point.qdrant_id, "{why}");
                assert_eq!(payload, stated(&given.point.payload), "{why}");
                assert_eq!(
                    resource_of(&payload),
                    Ok(Some(annotated.resource_id.clone())),
                    "{why}"
                );
                assert_eq!(
                    annotation_of(&payload),
                    Ok(Some(annotated.annotation_id.clone())),
                    "{why}"
                );
                let stamp = AnnotationStamp {
                    resource_id: Some(annotated.resource_id.clone()),
                    entity_types: annotated.entity_types.clone(),
                };
                assert_eq!(annotation_stamp_of(&payload), Ok(stamp), "{why}");
                let result = Value::Object(stated(&given.point.result));
                assert_eq!(read_result(&payload, 1.0), result, "{why}");
            }
            Case::DeclineStored(case) => {
                kinds.insert("declineStored");
                let given = case.decline_stored;
                // It is kept under the id made of its resource's id alone.
                assert_eq!(
                    qdrant_id(resource(&given.resource_id).as_str()),
                    given.point.qdrant_id,
                    "{}",
                    case.why
                );
            }
            Case::StampRead(case) => {
                kinds.insert("stampRead");
                let why = case.why;
                let payload = stated(&case.stamp_read.payload);
                match case.stamp_read.stamp {
                    Some(stamp) => {
                        let named = case.stamp_read.payload.resource_id.as_deref().map(resource);
                        assert_eq!(resource_of(&payload), Ok(named), "{why}");
                        let read = written_stamp(&stamp_of(&payload));
                        assert_eq!(read, Value::Object(stated(&stamp)), "{why}");
                    }
                    // A point that names no resource is no resource's: no stamp is read from it, and a listing leaves it out.
                    None => assert_eq!(resource_of(&payload), Ok(None), "{why}"),
                }
            }
            Case::AnnotationStampRead(case) => {
                kinds.insert("annotationStampRead");
                let why = case.why;
                let given = case.annotation_stamp_read;
                let payload = stated(&given.payload);
                match given.stamp {
                    Some(stamp) => {
                        let named = given
                            .payload
                            .annotation_id
                            .as_deref()
                            .map(|id| AnnotationId::new(id).expect("an annotation's id"));
                        assert_eq!(annotation_of(&payload), Ok(named), "{why}");
                        let read = annotation_stamp_of(&payload).expect("the stamp reads");
                        let written = written_annotation_stamp(&read);
                        assert_eq!(written, Value::Object(stated(&stamp)), "{why}");
                        // The members a listing asks a Qdrant for are all that is read: a payload of those alone says the same.
                        let asked_for: Map<String, Value> = payload
                            .iter()
                            .filter(|(member, _)| {
                                ANNOTATION_STAMP_MEMBERS.contains(&member.as_str())
                            })
                            .map(|(member, value)| (member.clone(), value.clone()))
                            .collect();
                        assert_eq!(annotation_of(&asked_for), annotation_of(&payload), "{why}");
                        let alone = annotation_stamp_of(&asked_for);
                        assert_eq!(alone, annotation_stamp_of(&payload), "{why}");
                    }
                    // A point that names no annotation is no annotation's: no stamp is read from it, and a listing leaves it out.
                    None => assert_eq!(annotation_of(&payload), Ok(None), "{why}"),
                }
            }
            Case::ResultRead(case) => {
                kinds.insert("resultRead");
                // A result is read the same from a point of either collection: which one a case names changes nothing here.
                let given = case.result_read;
                let payload = stated(&given.payload);
                let result = Value::Object(stated(&given.result));
                assert_eq!(read_result(&payload, given.score), result, "{}", case.why);
            }
            Case::CollectionsNamed(case) => {
                kinds.insert("collectionsNamed");
                let given = case.collections_named;
                kbs.push(given.kb);
                names.extend([
                    given.names.resources,
                    given.names.annotations,
                    given.names.declined,
                ]);
            }
        }
    }
    let every = BTreeSet::from([
        "resourceStored",
        "annotationStored",
        "declineStored",
        "stampRead",
        "annotationStampRead",
        "resultRead",
        "collectionsNamed",
    ]);
    assert_eq!(
        kinds, every,
        "a kind of case the table states no case of runs nothing here"
    );
    // Two knowledge bases whose collections met in one name would read and purge each other's points.
    assert_eq!(
        kbs.iter().collect::<BTreeSet<_>>().len(),
        kbs.len(),
        "a knowledge base is named twice"
    );
    assert_eq!(
        names.iter().collect::<BTreeSet<_>>().len(),
        names.len(),
        "two collections share a name"
    );
}

#[test]
fn a_payload_whose_resource_is_no_id_is_refused_and_one_that_names_none_is_no_resources() {
    let mut payload = Map::new();
    payload.insert("text".into(), json!("a passage"));
    assert_eq!(resource_of(&payload), Ok(None));
    assert!(
        result_of(&payload, 1.0).is_err(),
        "a point that names no resource is no result"
    );
    payload.insert("resourceId".into(), json!("not an id/at all"));
    assert!(resource_of(&payload).is_err());
    assert!(result_of(&payload, 1.0).is_err());
}

#[test]
fn a_point_with_no_text_is_no_result() {
    let mut payload = Map::new();
    payload.insert("resourceId".into(), json!("res-a"));
    assert!(result_of(&payload, 1.0).is_err());
}
