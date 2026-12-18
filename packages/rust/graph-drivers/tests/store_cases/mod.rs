//! What every store of the graph answers after a history of writes:
//! Protocol's `specs/src/graph/store-cases.json`, run against a store and
//! the readers of what it wrote.
//!
//! Each case runs on a graph that holds nothing: its writes in order, then
//! its reads. A write the case says is refused must be refused, by a refusal
//! that names the word the case states: what the codec refuses, or what the
//! graph does not hold, and never a failure to ask the database. A write
//! that is not refused answers the resource or the annotation as the store
//! then holds it: what the store reads of it next. Each read is made by the
//! store, and then by each reader; `annotationRead` is the store's alone,
//! since a reader has no read of an annotation by its id.
//!
//! One runner, for the store in memory (`tests/memory.rs`) and for each
//! store of a database against a real one (its `examples/*_live.rs`). Every
//! write and read is matched by its kind with no arm for a kind not named,
//! and every member of each is named with no `..`: a table that grows a
//! kind or a member fails to compile here. And every kind is run by some
//! case, or the run fails.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use xynolog::protocol_data::{
    GraphStoreCasesAnnotationDeleted, GraphStoreCasesAnnotationRead,
    GraphStoreCasesAnnotationStored, GraphStoreCasesAnnotationUpdated,
    GraphStoreCasesAnnotationsOfResource, GraphStoreCasesAnswers, GraphStoreCasesAnswersItem,
    GraphStoreCasesAnswersValue, GraphStoreCasesCasesItem as History, GraphStoreCasesCleared,
    GraphStoreCasesConnections, GraphStoreCasesEntityTypesCounted, GraphStoreCasesMotivation,
    GraphStoreCasesReadsItem as Read, GraphStoreCasesReferencedBy, GraphStoreCasesResourceChanged,
    GraphStoreCasesResourceDeleted, GraphStoreCasesResourceRead, GraphStoreCasesResourceStored,
    GraphStoreCasesResourcesListed, GraphStoreCasesWritesItem as Write, graph_store_cases,
};
use xynolog::read_as;
use xynolog::types::{Annotation, AnnotationId, Motivation, ResourceDescriptor, ResourceId};
use xynolog_graph::store::{GraphDatabase, GraphError, GraphReader, ResourceChange, ResourceQuery};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// The change a row of the table states: whether the resource is archived,
/// its entity types, or both. A row that states neither fails, since
/// `ResourceChange` cannot state that change.
fn change(archived: Option<bool>, entity_types: Option<&Vec<String>>, why: &str) -> ResourceChange {
    match (archived, entity_types) {
        (Some(archived), None) => ResourceChange::Archived(archived),
        (None, Some(entity_types)) => ResourceChange::EntityTypes(entity_types.clone()),
        (Some(archived), Some(entity_types)) => ResourceChange::ArchivedAndEntityTypes {
            archived,
            entity_types: entity_types.clone(),
        },
        (None, None) => panic!(
            "{why}: the table changes a resource stating neither whether it is archived nor its entity types, a change `ResourceChange` cannot state"
        ),
    }
}

/// Hold `store`, and each of `readers` of the graph it writes, to every
/// case of the table. Each is connected already. The graph is cleared before
/// each case and after the last.
pub async fn hold_every_case<S: GraphDatabase, R: GraphReader>(store: &S, readers: &[R]) {
    let histories = graph_store_cases(&protocol())
        .expect("the store table reads as its type")
        .cases;
    every_kind_is_run(&histories);
    for History { why, writes, reads } in &histories {
        store.clear_database().await.expect("the graph is cleared");
        for (at, write) in writes.iter().enumerate() {
            written(store, write, &format!("{why}, write {at}")).await;
        }
        for (at, read) in reads.iter().enumerate() {
            let why = format!("{why}, read {at}");
            match read {
                Read::AnnotationRead(read) => annotation_read(store, read, &why).await,
                read => {
                    answered(store, read, &why).await;
                    for reader in readers {
                        answered(reader, read, &format!("{why}, by a reader")).await;
                    }
                }
            }
        }
    }
    store.clear_database().await.expect("the graph is cleared");
}

/// Every kind of write and of read is run by some case: a kind the table
/// states no case of holds nothing here.
fn every_kind_is_run(histories: &[History]) {
    let mut kinds = BTreeSet::new();
    for history in histories {
        kinds.extend(history.writes.iter().map(write_kind));
        kinds.extend(history.reads.iter().map(read_kind));
    }
    let every = BTreeSet::from([
        "resourceStored",
        "resourceChanged",
        "resourceDeleted",
        "annotationStored",
        "annotationUpdated",
        "annotationDeleted",
        "cleared",
        "resourceRead",
        "resourcesListed",
        "annotationRead",
        "annotationsOfResource",
        "referencedBy",
        "connections",
        "entityTypesCounted",
    ]);
    assert_eq!(kinds, every, "a kind the table runs no case of");
}

fn write_kind(write: &Write) -> &'static str {
    match write {
        Write::ResourceStored(_) => "resourceStored",
        Write::ResourceChanged(_) => "resourceChanged",
        Write::ResourceDeleted(_) => "resourceDeleted",
        Write::AnnotationStored(_) => "annotationStored",
        Write::AnnotationUpdated(_) => "annotationUpdated",
        Write::AnnotationDeleted(_) => "annotationDeleted",
        Write::Cleared(_) => "cleared",
    }
}

fn read_kind(read: &Read) -> &'static str {
    match read {
        Read::ResourceRead(_) => "resourceRead",
        Read::ResourcesListed(_) => "resourcesListed",
        Read::AnnotationRead(_) => "annotationRead",
        Read::AnnotationsOfResource(_) => "annotationsOfResource",
        Read::ReferencedBy(_) => "referencedBy",
        Read::Connections(_) => "connections",
        Read::EntityTypesCounted(_) => "entityTypesCounted",
    }
}

/// A value as JSON, as the wire writes it.
fn as_json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("it writes as JSON")
}

fn resource_id(id: &str) -> ResourceId {
    ResourceId::new(id).expect("the table's resource id is one")
}

fn annotation_id(id: &str) -> AnnotationId {
    AnnotationId::new(id).expect("the table's annotation id is one")
}

/// The ids of what a read answers, in the order it answers them.
fn ids<'a>(answered: impl IntoIterator<Item = &'a Annotation>) -> Vec<&'a str> {
    answered.into_iter().map(|each| each.id.as_str()).collect()
}

fn motivation(stated: GraphStoreCasesMotivation) -> Motivation {
    match stated {
        GraphStoreCasesMotivation::Assessing => Motivation::Assessing,
        GraphStoreCasesMotivation::Commenting => Motivation::Commenting,
        GraphStoreCasesMotivation::Highlighting => Motivation::Highlighting,
        GraphStoreCasesMotivation::Linking => Motivation::Linking,
        GraphStoreCasesMotivation::Tagging => Motivation::Tagging,
    }
}

/// That a write was refused, naming `word`, as a store refuses one: by what
/// the codec refuses, or by what the graph does not hold. A database that
/// failed to answer has refused nothing.
fn refused<T: Debug>(answered: Result<T, GraphError>, word: &str, why: &str) {
    match answered {
        Ok(answered) => panic!("{why}: answered {answered:?}, where it is refused naming {word}"),
        Err(
            refusal @ (GraphError::ResourceAbsent(_)
            | GraphError::AnnotationAbsent(_)
            | GraphError::Codec(_)),
        ) => assert!(
            refusal.to_string().contains(word),
            "{why}: refused as \"{refusal}\", which does not name {word}"
        ),
        Err(failed) => panic!("{why}: failed as \"{failed}\", where it is refused naming {word}"),
    }
}

/// One write of a history. What it answers is what the store then reads of
/// what it wrote.
async fn written<S: GraphDatabase>(store: &S, write: &Write, why: &str) {
    match write {
        Write::ResourceStored(GraphStoreCasesResourceStored {
            write: _,
            resource,
            refused: refusal,
        }) => {
            let resource: ResourceDescriptor =
                read_as(resource.clone()).expect("the table's resource is one");
            let answered = store.create_resource(&resource).await;
            match refusal {
                Some(word) => refused(answered, word, why),
                None => {
                    let answered = answered.expect(why);
                    let read = store.get_resource(&resource.id).await.expect(why);
                    assert_eq!(
                        Some(as_json(&answered)),
                        read.map(|read| as_json(&read)),
                        "{why}"
                    );
                }
            }
        }
        Write::ResourceChanged(GraphStoreCasesResourceChanged {
            write: _,
            resource_id: id,
            archived,
            entity_types,
            refused: refusal,
        }) => {
            let id = resource_id(id);
            let change = change(*archived, entity_types.as_ref(), why);
            let answered = store.update_resource(&id, &change).await;
            match refusal {
                Some(word) => refused(answered, word, why),
                None => {
                    let answered = answered.expect(why);
                    let read = store.get_resource(&id).await.expect(why);
                    assert_eq!(
                        Some(as_json(&answered)),
                        read.map(|read| as_json(&read)),
                        "{why}"
                    );
                }
            }
        }
        Write::ResourceDeleted(GraphStoreCasesResourceDeleted {
            write: _,
            resource_id: id,
        }) => store.delete_resource(&resource_id(id)).await.expect(why),
        Write::AnnotationStored(GraphStoreCasesAnnotationStored {
            write: _,
            annotation,
            refused: refusal,
        }) => {
            let annotation: Annotation =
                read_as(annotation.clone()).expect("the table's annotation is one");
            let answered = store.create_annotation(&annotation).await;
            match refusal {
                Some(word) => refused(answered, word, why),
                None => {
                    let answered = answered.expect(why);
                    let read = store.get_annotation(&annotation.id).await.expect(why);
                    assert_eq!(
                        Some(as_json(&answered)),
                        read.map(|read| as_json(&read)),
                        "{why}"
                    );
                }
            }
        }
        Write::AnnotationUpdated(GraphStoreCasesAnnotationUpdated {
            write: _,
            annotation_id: id,
            updates,
            refused: refusal,
        }) => {
            let id = annotation_id(id);
            let Value::Object(updates) = as_json(updates) else {
                panic!("{why}: the table's updates are no object");
            };
            let answered = store.update_annotation(&id, &updates).await;
            match refusal {
                Some(word) => refused(answered, word, why),
                None => {
                    let answered = answered.expect(why);
                    let read = store.get_annotation(&id).await.expect(why);
                    assert_eq!(
                        Some(as_json(&answered)),
                        read.map(|read| as_json(&read)),
                        "{why}"
                    );
                }
            }
        }
        Write::AnnotationDeleted(GraphStoreCasesAnnotationDeleted {
            write: _,
            annotation_id: id,
        }) => store
            .delete_annotation(&annotation_id(id))
            .await
            .expect(why),
        Write::Cleared(GraphStoreCasesCleared { write: _ }) => {
            store.clear_database().await.expect(why);
        }
    }
}

/// The store's own read of an annotation, which a reader has none of.
async fn annotation_read<S: GraphDatabase>(
    store: &S,
    read: &GraphStoreCasesAnnotationRead,
    why: &str,
) {
    let GraphStoreCasesAnnotationRead {
        read: _,
        annotation_id: id,
        answers,
    } = read;
    let held = store.get_annotation(&annotation_id(id)).await.expect(why);
    assert_eq!(held.map(|held| as_json(&held)), *answers, "{why}");
}

/// One read of a history, made by a reader of the graph, which a store is
/// too: it answers what the case says.
async fn answered<G: GraphReader>(reader: &G, read: &Read, why: &str) {
    match read {
        Read::ResourceRead(GraphStoreCasesResourceRead {
            read: _,
            resource_id: id,
            answers,
        }) => {
            let held = reader.get_resource(&resource_id(id)).await.expect(why);
            assert_eq!(held.map(|held| as_json(&held)), *answers, "{why}");
        }
        Read::ResourcesListed(GraphStoreCasesResourcesListed {
            read: _,
            entity_types,
            search,
            archived,
            offset,
            limit,
            answers: GraphStoreCasesAnswers { resources, total },
        }) => {
            let query = ResourceQuery {
                entity_types: entity_types.clone(),
                search: search.clone(),
                archived: *archived,
                offset: usize::try_from(*offset).expect("an offset"),
                limit: usize::try_from(*limit).expect("a limit"),
            };
            let listing = reader.list_resources(&query).await.expect(why);
            let listed: Vec<&str> = listing
                .resources
                .iter()
                .map(|each| each.id.as_str())
                .collect();
            let stated: Vec<&str> = resources.iter().map(String::as_str).collect();
            let total_stated = usize::try_from(*total).expect("a total");
            assert_eq!((listed, listing.total), (stated, total_stated), "{why}");
        }
        Read::AnnotationRead(_) => {
            unreachable!("{why}: an annotation by its id is read by the store alone")
        }
        Read::AnnotationsOfResource(GraphStoreCasesAnnotationsOfResource {
            read: _,
            resource_id: id,
            answers,
        }) => {
            let on_it = reader
                .get_resource_annotations(&resource_id(id))
                .await
                .expect(why);
            assert_eq!(ids(&on_it), *answers, "{why}");
        }
        Read::ReferencedBy(GraphStoreCasesReferencedBy {
            read: _,
            resource_id: id,
            motivation: of,
            answers,
        }) => {
            let linking = reader
                .get_resource_referenced_by(&resource_id(id), of.map(motivation))
                .await
                .expect(why);
            assert_eq!(ids(&linking), *answers, "{why}");
        }
        Read::Connections(GraphStoreCasesConnections {
            read: _,
            resource_id: id,
            answers,
        }) => {
            let connections = reader
                .get_resource_connections(&resource_id(id))
                .await
                .expect(why);
            // The connections, and the annotations of each, are sets.
            let answered: BTreeMap<&str, (BTreeSet<&str>, bool)> = connections
                .iter()
                .map(|each| {
                    (
                        each.target_resource.id.as_str(),
                        (
                            ids(&each.annotations).into_iter().collect(),
                            each.bidirectional,
                        ),
                    )
                })
                .collect();
            assert_eq!(
                answered.len(),
                connections.len(),
                "{why}: one connection for each resource linked to"
            );
            let stated: BTreeMap<&str, (BTreeSet<&str>, bool)> = answers
                .iter()
                .map(
                    |(
                        to,
                        GraphStoreCasesAnswersValue {
                            annotations,
                            bidirectional,
                        },
                    )| {
                        (
                            to.as_str(),
                            (
                                annotations.iter().map(String::as_str).collect(),
                                *bidirectional,
                            ),
                        )
                    },
                )
                .collect();
            assert_eq!(answered, stated, "{why}");
        }
        Read::EntityTypesCounted(GraphStoreCasesEntityTypesCounted { read: _, answers }) => {
            let counted = reader.get_entity_type_stats().await.expect(why);
            let answered: Vec<(&str, u64)> = counted
                .iter()
                .map(|each| (each.entity_type.as_str(), each.count))
                .collect();
            let stated: Vec<(&str, u64)> = answers
                .iter()
                .map(|GraphStoreCasesAnswersItem { r#type, count }| {
                    (r#type.as_str(), u64::try_from(*count).expect("a count"))
                })
                .collect();
            assert_eq!(answered, stated, "{why}");
        }
    }
}
