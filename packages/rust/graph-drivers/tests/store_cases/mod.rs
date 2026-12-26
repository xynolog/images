//! What every store of the graph answers after a history of writes:
//! Protocol's `specs/src/graph/store-cases.json`, run against a store and
//! the readers of what it wrote.
//!
//! Each case runs on a graph that holds nothing: its writes in order, then
//! its reads. Every write and every read runs, whether or not one before it
//! answered otherwise than the case says, and so does every case: the run
//! fails at its end, naming every case that failed and each step of it that
//! answered otherwise. A write the case says is refused must be refused, by
//! a refusal that names the word the case states: what the codec refuses, or what the
//! graph does not hold, and never a failure to ask the database. A write
//! that is not refused answers the resource or the annotation as the store
//! then holds it: what the store reads of it next. Each read is made by the
//! store, and then by each reader; `annotationRead` and `conversationRead`
//! are the store's alone, since a reader has no read of either by its id.
//!
//! One runner, for the store in memory (`tests/memory.rs`) and for each
//! store of a database against a real one (its `examples/*_live.rs`). Every
//! write and read is matched by its kind with no arm for a kind not named,
//! and every member of each is named with no `..`: a table that grows a
//! kind or a member fails to compile here. And every kind is run by some
//! case, or the run fails.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Debug, Display};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use xynolog::protocol_data::{
    GraphStoreCasesAnnotationDeleted, GraphStoreCasesAnnotationRead,
    GraphStoreCasesAnnotationStored, GraphStoreCasesAnnotationUpdated,
    GraphStoreCasesAnnotationsOfResource, GraphStoreCasesAnswers, GraphStoreCasesAnswersItem,
    GraphStoreCasesAnswersValue, GraphStoreCasesCasesItem as History, GraphStoreCasesCleared,
    GraphStoreCasesConnections, GraphStoreCasesConversationDeleted,
    GraphStoreCasesConversationRead, GraphStoreCasesConversationReadAnswers,
    GraphStoreCasesEntityTypesCounted, GraphStoreCasesEntityTypesCountedAnswersItem,
    GraphStoreCasesKind, GraphStoreCasesMotivation, GraphStoreCasesReadsItem as Read,
    GraphStoreCasesReferencedBy, GraphStoreCasesResourceChanged, GraphStoreCasesResourceDeleted,
    GraphStoreCasesResourceRead, GraphStoreCasesResourceStored, GraphStoreCasesResourcesListed,
    GraphStoreCasesTextsGiven, GraphStoreCasesTurnStored, GraphStoreCasesTurnsItem,
    GraphStoreCasesWritesItem as Write, graph_store_cases,
};
use xynolog::read_as;
use xynolog::types::{
    Annotation, AnnotationId, ConversationId, Motivation, ResourceDescriptor, ResourceId, TurnId,
};
use xynolog_graph::store::{
    AddedTurn, GraphConversation, GraphDatabase, GraphError, GraphReader, GraphTurn, Reference,
    ResourceChange, ResourceQuery,
};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// How a step of a case answered otherwise than the case says: the step,
/// and what it answered.
type Failed = String;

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
/// each case and after the last. Fails naming every case that failed, and
/// how.
pub async fn hold_every_case<S: GraphDatabase, R: GraphReader>(store: &S, readers: &[R]) {
    let histories = graph_store_cases(&protocol())
        .expect("the store table reads as its type")
        .cases;
    every_kind_is_run(&histories);
    let mut failures = Vec::new();
    for history in &histories {
        store.clear_database().await.expect("the graph is cleared");
        let failed = held(store, readers, history).await;
        if !failed.is_empty() {
            failures.push(format!("{}\n    {}", history.why, failed.join("\n    ")));
        }
    }
    store.clear_database().await.expect("the graph is cleared");
    assert!(
        failures.is_empty(),
        "{} of the table's {} cases failed:\n- {}",
        failures.len(),
        histories.len(),
        failures.join("\n- ")
    );
}

/// One case: its writes, then its reads, and each that answered otherwise
/// than it says.
async fn held<S: GraphDatabase, R: GraphReader>(
    store: &S,
    readers: &[R],
    History {
        why: _,
        writes,
        reads,
    }: &History,
) -> Vec<Failed> {
    let mut failed = Vec::new();
    for (at, write) in writes.iter().enumerate() {
        failed.extend(written(store, write, &format!("write {at}")).await.err());
    }
    for (at, read) in reads.iter().enumerate() {
        let step = format!("read {at}");
        match read {
            Read::AnnotationRead(read) => {
                failed.extend(annotation_read(store, read, &step).await.err());
            }
            Read::ConversationRead(read) => {
                failed.extend(conversation_read(store, read, &step).await.err());
            }
            read => {
                failed.extend(answered(store, read, &step).await.err());
                for reader in readers {
                    failed.extend(
                        answered(reader, read, &format!("{step}, by a reader"))
                            .await
                            .err(),
                    );
                }
            }
        }
    }
    failed
}

/// That `answered` is what the table `stated`.
fn same<T: PartialEq + Debug>(answered: T, stated: T, why: &str) -> Result<(), Failed> {
    if answered == stated {
        Ok(())
    } else {
        Err(format!(
            "{why}: answered {answered:?}, where the table says {stated:?}"
        ))
    }
}

/// What a store or a reader answered, where the case says it answers.
fn answer<T, E: Display>(answered: Result<T, E>, why: &str) -> Result<T, Failed> {
    answered.map_err(|failed| format!("{why}: failed as \"{failed}\""))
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
        "turnStored",
        "textsGiven",
        "conversationDeleted",
        "cleared",
        "resourceRead",
        "resourcesListed",
        "annotationRead",
        "annotationsOfResource",
        "referencedBy",
        "conversationRead",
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
        Write::TurnStored(_) => "turnStored",
        Write::TextsGiven(_) => "textsGiven",
        Write::ConversationDeleted(_) => "conversationDeleted",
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
        Read::ConversationRead(_) => "conversationRead",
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

fn conversation_id(id: &str) -> ConversationId {
    ConversationId::new(id).expect("the table's conversation id is one")
}

fn turn_id(id: &str) -> TurnId {
    TurnId::new(id).expect("the table's turn id is one")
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
fn refused<T: Debug>(answered: Result<T, GraphError>, word: &str, why: &str) -> Result<(), Failed> {
    match answered {
        Ok(answered) => Err(format!(
            "{why}: answered {answered:?}, where it is refused naming {word}"
        )),
        Err(
            refusal @ (GraphError::ResourceAbsent(_)
            | GraphError::AnnotationAbsent(_)
            | GraphError::ConversationAbsent(_)
            | GraphError::TurnAbsent { .. }
            | GraphError::Codec(_)),
        ) => {
            if refusal.to_string().contains(word) {
                Ok(())
            } else {
                Err(format!(
                    "{why}: refused as \"{refusal}\", which does not name {word}"
                ))
            }
        }
        Err(failed) => Err(format!(
            "{why}: failed as \"{failed}\", where it is refused naming {word}"
        )),
    }
}

/// One write of a history. What it answers is what the store then reads of
/// what it wrote.
async fn written<S: GraphDatabase>(store: &S, write: &Write, why: &str) -> Result<(), Failed> {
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
                    let answered = answer(answered, why)?;
                    let read = answer(store.get_resource(&resource.id).await, why)?;
                    same(
                        read.map(|read| as_json(&read)),
                        Some(as_json(&answered)),
                        &format!("{why}, read back"),
                    )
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
                    let answered = answer(answered, why)?;
                    let read = answer(store.get_resource(&id).await, why)?;
                    same(
                        read.map(|read| as_json(&read)),
                        Some(as_json(&answered)),
                        &format!("{why}, read back"),
                    )
                }
            }
        }
        Write::ResourceDeleted(GraphStoreCasesResourceDeleted {
            write: _,
            resource_id: id,
        }) => answer(store.delete_resource(&resource_id(id)).await, why),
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
                    let answered = answer(answered, why)?;
                    let read = answer(store.get_annotation(&annotation.id).await, why)?;
                    same(
                        read.map(|read| as_json(&read)),
                        Some(as_json(&answered)),
                        &format!("{why}, read back"),
                    )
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
                    let answered = answer(answered, why)?;
                    let read = answer(store.get_annotation(&id).await, why)?;
                    same(
                        read.map(|read| as_json(&read)),
                        Some(as_json(&answered)),
                        &format!("{why}, read back"),
                    )
                }
            }
        }
        Write::AnnotationDeleted(GraphStoreCasesAnnotationDeleted {
            write: _,
            annotation_id: id,
        }) => answer(store.delete_annotation(&annotation_id(id)).await, why),
        Write::TurnStored(GraphStoreCasesTurnStored {
            write: _,
            conversation_id: conversation,
            turn_id: turn,
            prior_turn_id,
            resource_id: message,
            created,
            refused: refusal,
        }) => {
            let added = AddedTurn {
                conversation_id: conversation_id(conversation),
                turn_id: turn_id(turn),
                turn: GraphTurn {
                    prior_turn_id: prior_turn_id.as_deref().map(turn_id),
                    resource_id: resource_id(message),
                },
                created: created.clone(),
            };
            let answered = store.store_turn(&added).await;
            match refusal {
                Some(word) => refused(answered, word, why),
                None => {
                    answer(answered, why)?;
                    let read = answer(store.get_conversation(&added.conversation_id).await, why)?;
                    same(
                        read.and_then(|read| read.turns.get(&added.turn_id).cloned()),
                        Some(added.turn),
                        &format!("{why}, read back"),
                    )
                }
            }
        }
        Write::TextsGiven(GraphStoreCasesTextsGiven {
            write: _,
            conversation_id: conversation,
            resource_ids,
            refused: refusal,
        }) => {
            let id = conversation_id(conversation);
            let given: Vec<ResourceId> = resource_ids.iter().map(|id| resource_id(id)).collect();
            let answered = store.give_texts(&id, &given).await;
            match refusal {
                Some(word) => refused(answered, word, why),
                None => {
                    answer(answered, why)?;
                    let read = answer(store.get_conversation(&id).await, why)?;
                    same(
                        read.is_some_and(|read| given.iter().all(|text| read.given.contains(text))),
                        true,
                        &format!("{why}, read back"),
                    )
                }
            }
        }
        Write::ConversationDeleted(GraphStoreCasesConversationDeleted {
            write: _,
            conversation_id: id,
        }) => answer(store.delete_conversation(&conversation_id(id)).await, why),
        Write::Cleared(GraphStoreCasesCleared { write: _ }) => {
            answer(store.clear_database().await, why)
        }
    }
}

/// The store's own read of an annotation, which a reader has none of.
async fn annotation_read<S: GraphDatabase>(
    store: &S,
    read: &GraphStoreCasesAnnotationRead,
    why: &str,
) -> Result<(), Failed> {
    let GraphStoreCasesAnnotationRead {
        read: _,
        annotation_id: id,
        answers,
    } = read;
    let held = answer(store.get_annotation(&annotation_id(id)).await, why)?;
    same(held.map(|held| as_json(&held)), answers.clone(), why)
}

/// The store's own read of a conversation, which a reader has none of. Its
/// turns and the texts given in it are sets.
async fn conversation_read<S: GraphDatabase>(
    store: &S,
    read: &GraphStoreCasesConversationRead,
    why: &str,
) -> Result<(), Failed> {
    let GraphStoreCasesConversationRead {
        read: _,
        conversation_id: id,
        answers,
    } = read;
    let id = conversation_id(id);
    let held = answer(store.get_conversation(&id).await, why)?;
    let stated = answers.as_ref().map(
        |GraphStoreCasesConversationReadAnswers {
             conversation_id: stated,
             created,
             turns,
             given,
         }| {
            assert_eq!(
                *stated,
                id.as_str(),
                "{why}: the table answers the one asked for"
            );
            let turns = turns.iter().map(
                |GraphStoreCasesTurnsItem {
                     turn_id: turn,
                     prior_turn_id,
                     resource_id: message,
                 }| {
                    let held = GraphTurn {
                        prior_turn_id: prior_turn_id.as_deref().map(turn_id),
                        resource_id: resource_id(message),
                    };
                    (turn_id(turn), held)
                },
            );
            GraphConversation {
                created: created.clone(),
                turns: turns.collect(),
                given: given.iter().map(|text| resource_id(text)).collect(),
            }
        },
    );
    same(held, stated, why)
}

/// One read of a history, made by a reader of the graph, which a store is
/// too: it answers what the case says.
async fn answered<G: GraphReader>(reader: &G, read: &Read, why: &str) -> Result<(), Failed> {
    match read {
        Read::ResourceRead(GraphStoreCasesResourceRead {
            read: _,
            resource_id: id,
            answers,
        }) => {
            let held = answer(reader.get_resource(&resource_id(id)).await, why)?;
            same(held.map(|held| as_json(&held)), answers.clone(), why)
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
            let listing = answer(reader.list_resources(&query).await, why)?;
            let listed: Vec<&str> = listing
                .resources
                .iter()
                .map(|each| each.id.as_str())
                .collect();
            let stated: Vec<&str> = resources.iter().map(String::as_str).collect();
            let total_stated = usize::try_from(*total).expect("a total");
            same((listed, listing.total), (stated, total_stated), why)
        }
        Read::AnnotationRead(_) => {
            unreachable!("{why}: an annotation by its id is read by the store alone")
        }
        Read::AnnotationsOfResource(GraphStoreCasesAnnotationsOfResource {
            read: _,
            resource_id: id,
            answers,
        }) => {
            let on_it = answer(reader.get_resource_annotations(&resource_id(id)).await, why)?;
            same(
                ids(&on_it),
                answers.iter().map(String::as_str).collect(),
                why,
            )
        }
        Read::ReferencedBy(GraphStoreCasesReferencedBy {
            read: _,
            resource_id: id,
            motivation: of,
            answers,
        }) => {
            let referring = answer(
                reader
                    .get_resource_referenced_by(&resource_id(id), of.map(motivation))
                    .await,
                why,
            )?;
            let referring: Vec<(GraphStoreCasesKind, &str)> = referring
                .iter()
                .map(|reference| match reference {
                    Reference::Annotation(annotation) => {
                        (GraphStoreCasesKind::Annotation, annotation.id.as_str())
                    }
                    Reference::Conversation(id) => (GraphStoreCasesKind::Conversation, id.as_str()),
                })
                .collect();
            let stated = answers
                .iter()
                .map(|GraphStoreCasesAnswersItem { kind, id }| (*kind, id.as_str()))
                .collect();
            same(referring, stated, why)
        }
        Read::ConversationRead(_) => {
            unreachable!("{why}: a conversation by its id is read by the store alone")
        }
        Read::Connections(GraphStoreCasesConnections {
            read: _,
            resource_id: id,
            answers,
        }) => {
            let connections = answer(reader.get_resource_connections(&resource_id(id)).await, why)?;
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
            same(
                answered.len(),
                connections.len(),
                &format!("{why}: one connection for each resource linked to"),
            )?;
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
            same(answered, stated, why)
        }
        Read::EntityTypesCounted(GraphStoreCasesEntityTypesCounted { read: _, answers }) => {
            let counted = answer(reader.get_entity_type_stats().await, why)?;
            let answered: Vec<(&str, u64)> = counted
                .iter()
                .map(|each| (each.entity_type.as_str(), each.count))
                .collect();
            let stated: Vec<(&str, u64)> = answers
                .iter()
                .map(
                    |GraphStoreCasesEntityTypesCountedAnswersItem { r#type, count }| {
                        (r#type.as_str(), u64::try_from(*count).expect("a count"))
                    },
                )
                .collect();
            same(answered, stated, why)
        }
    }
}
