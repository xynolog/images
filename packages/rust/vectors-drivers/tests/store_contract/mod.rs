//! What every store answers, whichever index it asks: the two tables a
//! `VectorStore` is held to.
//!
//! Protocol's `specs/src/vectors/store-cases.json` states histories of
//! writes and what each read then answers, and
//! `specs/src/vectors/payload-cases.json` states what a point is. Every
//! history is run here, and so are the stored parts of the payload table, by
//! what a store answers after the write: the stamp, each point's result by a
//! search with the point's own embedding, an annotation's stamp among those
//! listed, its motivation by a search that filters on it, and a decline
//! among those listed. The id and the payload of a point are held with no
//! store, by xynolog-vectors' `tests/payload_cases.rs`.
//!
//! One set of cases, run against the in-memory store (`tests/memory.rs`)
//! and against a real Qdrant (`examples/qdrant_live.rs`). Every write and
//! read is matched by its kind with no arm for a kind not named, so a table
//! that grows a kind fails to compile here.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use xynolog::protocol_data::{
    VectorsPayloadCasesCasesItem as PayloadCase, VectorsStoreCasesCasesItem as History,
    VectorsStoreCasesFilter, VectorsStoreCasesMotivation, VectorsStoreCasesReadsItem as Read,
    VectorsStoreCasesWritesItem as Write, vectors_payload_cases, vectors_store_cases,
};
use xynolog::types::{AnnotationId, Motivation, ResourceId};
use xynolog_vectors::store::{
    AnnotationPayload, AnnotationStamp, Declined, EmbeddingChunk, ResourceStamp, SearchFilter,
    SearchOptions, VectorSearchResult, VectorStore,
};

/// How closely a score is compared: the tables state one to six decimal places.
const SCORE_TOLERANCE: f64 = 0.000_001;

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// Hold the stores `empty` makes to both tables. `empty` is handed how wide
/// a case's vectors are, and answers a store that holds nothing.
pub async fn hold_every_case<S, F, Fut>(empty: F)
where
    S: VectorStore,
    F: Fn(usize) -> Fut,
    Fut: Future<Output = S>,
{
    let histories = vectors_store_cases(&protocol())
        .expect("the store table reads as its type")
        .cases;
    every_kind_is_stated(&histories);
    for history in &histories {
        let store = empty(width_of(history, &history.why)).await;
        for write in &history.writes {
            written(&store, write).await;
        }
        for (at, read) in history.reads.iter().enumerate() {
            answered(&store, read, &format!("{}, read {at}", history.why)).await;
        }
    }
    let payloads = vectors_payload_cases(&protocol())
        .expect("the payload table reads as its type")
        .cases;
    let mut stored = BTreeSet::new();
    for case in payloads {
        match case {
            PayloadCase::ResourceStored(case) => {
                stored.insert("resourceStored");
                let why = case.why;
                let given = case.resource_stored;
                let store = empty(width_of(&given, &why)).await;
                let resource_id = resource(&given.resource_id);
                let chunks = given
                    .chunks
                    .iter()
                    .map(|chunk| EmbeddingChunk {
                        chunk_index: u32::try_from(chunk.index).expect("a chunk's index"),
                        text: chunk.text.clone(),
                        embedding: chunk.embedding.clone(),
                    })
                    .collect::<Vec<_>>();
                store
                    .upsert_resource_vectors(
                        &resource_id,
                        &chunks,
                        &given.content_checksum,
                        &given.media_type,
                        &given.entity_types,
                        given.machine_read == Some(true),
                    )
                    .await
                    .expect("the put is written");
                let count = store.count().await.expect("the index is counted");
                assert_eq!(
                    count,
                    u64::try_from(given.points.len()).expect("a count"),
                    "{why}"
                );
                let stamp = store
                    .get_resource_stamp(&resource_id)
                    .await
                    .expect("the stamp is read")
                    .expect("a resource with points has a stamp");
                assert_eq!(written_stamp(&stamp), stated(&given.stamp), "{why}");
                let listed = store
                    .list_resource_stamps()
                    .await
                    .expect("the stamps are listed");
                assert_eq!(
                    listed,
                    BTreeMap::from([(resource_id.clone(), stamp)]),
                    "{why}"
                );
                // One point for each chunk, in the chunks' order, and each found by a search with its own embedding.
                for (chunk, point) in chunks.iter().zip(&given.points) {
                    let one = SearchOptions {
                        limit: 1,
                        score_threshold: None,
                        filter: None,
                    };
                    let found = store
                        .search_resources(&chunk.embedding, &one)
                        .await
                        .expect("the search is answered");
                    let what = format!("{why}, the point of chunk {}", chunk.chunk_index);
                    same_results(&found, &[stated(&point.result)], &what);
                }
            }
            PayloadCase::AnnotationStored(case) => {
                stored.insert("annotationStored");
                let why = case.why;
                let given = case.annotation_stored;
                let store = empty(width_of(&given, &why)).await;
                let annotated = AnnotationPayload {
                    annotation_id: annotation(&given.annotation_id),
                    resource_id: resource(&given.resource_id),
                    motivation: motivation(given.motivation),
                    entity_types: given.entity_types.clone(),
                    exact_text: given.text.clone(),
                    machine_read: given.machine_read == Some(true),
                };
                store
                    .upsert_annotation_vector(&given.embedding, &annotated)
                    .await
                    .expect("the put is written");
                let stamp = AnnotationStamp {
                    resource_id: Some(annotated.resource_id.clone()),
                    entity_types: annotated.entity_types.clone(),
                };
                let listed = store
                    .list_annotation_stamps()
                    .await
                    .expect("the stamps are listed");
                assert_eq!(
                    listed,
                    BTreeMap::from([(annotated.annotation_id.clone(), stamp)]),
                    "{why}"
                );
                // A result does not say an annotation's motivation: a search that filters on it shows it was kept.
                let of_its_motivation = SearchOptions {
                    limit: 1,
                    score_threshold: None,
                    filter: Some(SearchFilter {
                        motivation: Some(annotated.motivation),
                        ..SearchFilter::default()
                    }),
                };
                let found = store
                    .search_annotations(&given.embedding, &of_its_motivation)
                    .await
                    .expect("the search is answered");
                same_results(
                    &found,
                    &[stated(&given.point.result)],
                    &format!("{why}, the annotation's point"),
                );
            }
            PayloadCase::DeclineStored(case) => {
                stored.insert("declineStored");
                let why = case.why;
                let given = case.decline_stored;
                // A decline states no vector, so the index is of any width.
                let store = empty(2).await;
                let resource_id = resource(&given.resource_id);
                let declined = Declined {
                    content_checksum: given.content_checksum.clone(),
                    media_type: given.media_type.clone(),
                    reason: given.reason.clone(),
                };
                store
                    .decline_resource(&resource_id, &declined)
                    .await
                    .expect("the decline is written");
                let listed = store
                    .list_declined()
                    .await
                    .expect("the declined are listed");
                assert_eq!(
                    listed,
                    BTreeMap::from([(resource_id.clone(), declined.clone())]),
                    "{why}"
                );
                let remembered = store
                    .get_declined(&resource_id)
                    .await
                    .expect("the decline is read");
                assert_eq!(remembered, Some(declined), "{why}");
                let another = store
                    .get_declined(&resource("a-resource-nobody-declined"))
                    .await
                    .expect("the decline is read");
                assert_eq!(another, None, "{why}");
                // What is remembered is no point: nothing is counted, and the resource has no stamp.
                assert_eq!(
                    store.count().await.expect("the index is counted"),
                    0,
                    "{why}"
                );
                let stamp = store
                    .get_resource_stamp(&resource_id)
                    .await
                    .expect("the stamp is read");
                assert_eq!(stamp, None, "{why}");
                let stamps = store
                    .list_resource_stamps()
                    .await
                    .expect("the stamps are listed");
                assert!(stamps.is_empty(), "{why}");
            }
            PayloadCase::StampRead(_)
            | PayloadCase::AnnotationStampRead(_)
            | PayloadCase::ResultRead(_)
            | PayloadCase::CollectionsNamed(_) => {}
        }
    }
    let every = BTreeSet::from(["resourceStored", "annotationStored", "declineStored"]);
    assert_eq!(
        stored, every,
        "a stored part the payload table has no case of runs nothing here"
    );
}

/// Fail unless the store table states every kind of write and of read: a
/// kind nothing states would run nothing here.
fn every_kind_is_stated(histories: &[History]) {
    let writes: BTreeSet<&str> = histories
        .iter()
        .flat_map(|history| history.writes.iter().map(write_kind))
        .collect();
    let reads: BTreeSet<&str> = histories
        .iter()
        .flat_map(|history| history.reads.iter().map(read_kind))
        .collect();
    let every_write = BTreeSet::from([
        "resourcePut",
        "annotationPut",
        "entityTypesRewritten",
        "annotationEntityTypesRewritten",
        "resourceDeleted",
        "annotationDeleted",
        "annotationsOfResourceDeleted",
        "resourceDeclined",
        "madeAnew",
    ]);
    let every_read = BTreeSet::from([
        "resourcesSearched",
        "annotationsSearched",
        "searchedByResource",
        "counted",
        "stampsListed",
        "stampRead",
        "annotationStampsListed",
        "declinedListed",
        "indexStampRead",
    ]);
    assert_eq!(writes, every_write);
    assert_eq!(reads, every_read);
}

fn write_kind(write: &Write) -> &'static str {
    match write {
        Write::ResourcePut(_) => "resourcePut",
        Write::AnnotationPut(_) => "annotationPut",
        Write::EntityTypesRewritten(_) => "entityTypesRewritten",
        Write::AnnotationEntityTypesRewritten(_) => "annotationEntityTypesRewritten",
        Write::ResourceDeleted(_) => "resourceDeleted",
        Write::AnnotationDeleted(_) => "annotationDeleted",
        Write::AnnotationsOfResourceDeleted(_) => "annotationsOfResourceDeleted",
        Write::ResourceDeclined(_) => "resourceDeclined",
        Write::MadeAnew(_) => "madeAnew",
    }
}

fn read_kind(read: &Read) -> &'static str {
    match read {
        Read::ResourcesSearched(_) => "resourcesSearched",
        Read::AnnotationsSearched(_) => "annotationsSearched",
        Read::SearchedByResource(_) => "searchedByResource",
        Read::Counted(_) => "counted",
        Read::StampsListed(_) => "stampsListed",
        Read::StampRead(_) => "stampRead",
        Read::AnnotationStampsListed(_) => "annotationStampsListed",
        Read::DeclinedListed(_) => "declinedListed",
        Read::IndexStampRead(_) => "indexStampRead",
    }
}

/// Do one write of a history.
async fn written<S: VectorStore>(store: &S, write: &Write) {
    let done = match write {
        Write::ResourcePut(put) => {
            let chunks = put
                .chunks
                .iter()
                .map(|chunk| EmbeddingChunk {
                    chunk_index: u32::try_from(chunk.index).expect("a chunk's index"),
                    text: chunk.text.clone(),
                    embedding: chunk.embedding.clone(),
                })
                .collect::<Vec<_>>();
            store
                .upsert_resource_vectors(
                    &resource(&put.resource_id),
                    &chunks,
                    &put.content_checksum,
                    &put.media_type,
                    &put.entity_types,
                    put.machine_read.is_some(),
                )
                .await
        }
        Write::AnnotationPut(put) => {
            let annotated = AnnotationPayload {
                annotation_id: annotation(&put.annotation_id),
                resource_id: resource(&put.resource_id),
                motivation: motivation_of(put.motivation),
                entity_types: put.entity_types.clone(),
                exact_text: put.text.clone(),
                machine_read: put.machine_read.is_some(),
            };
            store
                .upsert_annotation_vector(&put.embedding, &annotated)
                .await
        }
        Write::EntityTypesRewritten(rewritten) => {
            store
                .update_resource_entity_types(
                    &resource(&rewritten.resource_id),
                    &rewritten.entity_types,
                )
                .await
        }
        Write::AnnotationEntityTypesRewritten(rewritten) => {
            store
                .update_annotation_entity_types(
                    &annotation(&rewritten.annotation_id),
                    &rewritten.entity_types,
                )
                .await
        }
        Write::ResourceDeleted(deleted) => {
            store
                .delete_resource_vectors(&resource(&deleted.resource_id))
                .await
        }
        Write::AnnotationDeleted(deleted) => {
            store
                .delete_annotation_vector(&annotation(&deleted.annotation_id))
                .await
        }
        Write::AnnotationsOfResourceDeleted(deleted) => {
            store
                .delete_annotation_vectors_for_resource(&resource(&deleted.resource_id))
                .await
        }
        Write::ResourceDeclined(declined) => {
            let remembered = Declined {
                content_checksum: declined.content_checksum.clone(),
                media_type: declined.media_type.clone(),
                reason: declined.reason.clone(),
            };
            store
                .decline_resource(&resource(&declined.resource_id), &remembered)
                .await
        }
        Write::MadeAnew(made) => store.make_anew(&made.stamp).await,
    };
    done.unwrap_or_else(|failed| panic!("{} was not written: {failed}", write_kind(write)));
}

/// Make one read of a history, and hold the store to what the table says it answers.
async fn answered<S: VectorStore>(store: &S, read: &Read, what: &str) {
    let what = format!("{what}, {}", read_kind(read));
    match read {
        Read::ResourcesSearched(searched) => {
            let options = SearchOptions {
                limit: limit(searched.limit),
                score_threshold: searched.score_threshold,
                filter: searched.filter.as_ref().map(filter),
            };
            let found = store
                .search_resources(&searched.embedding, &options)
                .await
                .expect("the search is answered");
            let answers: Vec<Value> = searched.answers.iter().map(stated).collect();
            same_results(&found, &answers, &what);
        }
        Read::AnnotationsSearched(searched) => {
            let options = SearchOptions {
                limit: limit(searched.limit),
                score_threshold: searched.score_threshold,
                filter: searched.filter.as_ref().map(|stated| SearchFilter {
                    entity_types: stated.entity_types.clone().unwrap_or_default(),
                    exclude_entity_types: stated.exclude_entity_types.clone().unwrap_or_default(),
                    resource_id: stated.resource_id.as_deref().map(resource),
                    exclude_resource_id: stated.exclude_resource_id.as_deref().map(resource),
                    motivation: stated.motivation.map(motivation_of),
                }),
            };
            let found = store
                .search_annotations(&searched.embedding, &options)
                .await
                .expect("the search is answered");
            let answers: Vec<Value> = searched.answers.iter().map(stated).collect();
            same_results(&found, &answers, &what);
        }
        Read::SearchedByResource(searched) => {
            let options = SearchOptions {
                limit: limit(searched.limit),
                score_threshold: searched.score_threshold,
                filter: searched.filter.as_ref().map(filter),
            };
            let found = store
                .search_by_resource(&resource(&searched.resource_id), &options)
                .await
                .expect("the search is answered");
            let answers: Vec<Value> = searched.answers.iter().map(stated).collect();
            same_results(&found, &answers, &what);
        }
        Read::Counted(counted) => {
            let count = store.count().await.expect("the index is counted");
            assert_eq!(
                i64::try_from(count).expect("a count"),
                counted.answers,
                "{what}"
            );
        }
        Read::StampsListed(listed) => {
            let stamps = store
                .list_resource_stamps()
                .await
                .expect("the stamps are listed");
            let answered: BTreeMap<String, Value> = stamps
                .iter()
                .map(|(of, stamp)| (of.as_str().to_owned(), written_stamp(stamp)))
                .collect();
            let answers: BTreeMap<String, Value> = listed
                .answers
                .iter()
                .map(|(of, stamp)| (of.clone(), stated(stamp)))
                .collect();
            assert_eq!(answered, answers, "{what}");
        }
        Read::StampRead(read) => {
            let found = store
                .get_resource_stamp(&resource(&read.resource_id))
                .await
                .expect("the stamp is read");
            // A read that states no answer is of a resource with no points.
            assert_eq!(
                found.as_ref().map(written_stamp),
                read.answers.as_ref().map(stated),
                "{what}"
            );
        }
        Read::AnnotationStampsListed(listed) => {
            let stamps = store
                .list_annotation_stamps()
                .await
                .expect("the stamps are listed");
            let answered: BTreeMap<String, Value> = stamps
                .iter()
                .map(|(of, stamp)| (of.as_str().to_owned(), written_annotation_stamp(stamp)))
                .collect();
            let answers: BTreeMap<String, Value> = listed
                .answers
                .iter()
                .map(|(of, stamp)| (of.clone(), stated(stamp)))
                .collect();
            assert_eq!(answered, answers, "{what}");
        }
        Read::DeclinedListed(listed) => {
            let remembered = store
                .list_declined()
                .await
                .expect("the declined are listed");
            let answered: BTreeMap<String, Value> = remembered
                .iter()
                .map(|(of, declined)| {
                    let written = json!({
                        "contentChecksum": declined.content_checksum,
                        "mediaType": declined.media_type,
                        "reason": declined.reason,
                    });
                    (of.as_str().to_owned(), written)
                })
                .collect();
            let answers: BTreeMap<String, Value> = listed
                .answers
                .iter()
                .map(|(of, declined)| (of.clone(), stated(declined)))
                .collect();
            assert_eq!(answered, answers, "{what}");
        }
        Read::IndexStampRead(read) => {
            let found = store
                .index_stamp()
                .await
                .expect("the index's stamp is read");
            // A read that states no answer is of an index that states no stamp.
            assert_eq!(found, read.answers, "{what}");
        }
    }
}

/// Hold what a search answered to the results a table states, in the
/// table's order: a score within the tolerance, and everything else exactly.
fn same_results(found: &[VectorSearchResult], stated: &[Value], what: &str) {
    let unscored = |result: &Value| {
        let mut result = result.as_object().expect("a result is an object").clone();
        result.remove("score");
        Value::Object(result)
    };
    let answered: Vec<Value> = found.iter().map(written_result).collect();
    let expected: Vec<Value> = stated.iter().map(unscored).collect();
    assert_eq!(
        answered.iter().map(unscored).collect::<Vec<_>>(),
        expected,
        "{what}"
    );
    for (at, (result, wanted)) in found.iter().zip(stated).enumerate() {
        let score = wanted["score"].as_f64().expect("a result states its score");
        assert!(
            (result.score - score).abs() <= SCORE_TOLERANCE,
            "{what}: result {at} scores {}, not {score}",
            result.score
        );
    }
}

/// How wide a case's vectors are: every member named `embedding` anywhere
/// in it is as wide as the others, and a case states at least one.
fn width_of<T: serde::Serialize>(case: &T, what: &str) -> usize {
    fn widths(stated: &Value, found: &mut BTreeSet<usize>) {
        match stated {
            Value::Object(members) => {
                for (name, value) in members {
                    match (name.as_str(), value) {
                        ("embedding", Value::Array(numbers)) => {
                            found.insert(numbers.len());
                        }
                        _ => widths(value, found),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| widths(item, found)),
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    widths(
        &serde_json::to_value(case).expect("a case writes as JSON"),
        &mut found,
    );
    assert_eq!(
        found.len(),
        1,
        "{what} states vectors of {found:?} numbers: an index holds vectors of one width"
    );
    found.into_iter().next().expect("one width")
}

/// The filter a resources' search states. A list it leaves out lists none.
fn filter(stated: &VectorsStoreCasesFilter) -> SearchFilter {
    SearchFilter {
        entity_types: stated.entity_types.clone().unwrap_or_default(),
        exclude_entity_types: stated.exclude_entity_types.clone().unwrap_or_default(),
        resource_id: stated.resource_id.as_deref().map(resource),
        exclude_resource_id: stated.exclude_resource_id.as_deref().map(resource),
        motivation: None,
    }
}

fn limit(stated: i64) -> usize {
    usize::try_from(stated).expect("a limit is no negative number")
}

fn resource(id: &str) -> ResourceId {
    ResourceId::new(id).expect("the tables name resources by their ids")
}

fn annotation(id: &str) -> AnnotationId {
    AnnotationId::new(id).expect("the tables name annotations by their ids")
}

fn motivation_of(stated: VectorsStoreCasesMotivation) -> Motivation {
    serde_json::from_value(json!(stated.as_str())).expect("the table's motivations are the SDK's")
}

fn motivation(stated: xynolog::protocol_data::VectorsPayloadCasesMotivation) -> Motivation {
    serde_json::from_value(json!(stated.as_str())).expect("the table's motivations are the SDK's")
}

/// What a table states, as the JSON it is in the table.
fn stated<T: serde::Serialize>(stated: &T) -> Value {
    serde_json::to_value(stated).expect("a table's part writes as JSON")
}

/// A result as the tables state one, score and all.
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

/// A stamp as the tables state one: no checksum and no media type where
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

/// An annotation's stamp as the tables state one: no resource where its
/// point names none.
fn written_annotation_stamp(stamp: &AnnotationStamp) -> Value {
    let mut written = Map::new();
    written.insert("entityTypes".into(), json!(stamp.entity_types));
    if let Some(resource_id) = &stamp.resource_id {
        written.insert("resourceId".into(), json!(resource_id.as_str()));
    }
    Value::Object(written)
}
