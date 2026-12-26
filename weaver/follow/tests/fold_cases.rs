//! The Weaver's fold, held to Protocol's `specs/src/weaver/fold-cases.json`.
//!
//! The table is the one every implementation of the Weaver runs: a case is a
//! history of recorded events and the graph it must leave, so the rule of
//! each event is stated once and not once for each language.
//!
//! A case's history is applied here event by event, in the order it is
//! delivered, to the graph in memory of `xynolog-graph-drivers`, the store
//! Protocol's store table holds, by the function the follower applies each
//! event with (`xynolog_weaver_follow::apply`). Of what the table states of
//! the follower around the fold, this holds what the fold decides:
//! `refused`, the events it refuses; and `applied`, which is each resource's
//! last event where no event stops its log, as one the fold cannot read or
//! whose write the graph refuses would. The cursor and the signal on
//! `weave:applied` are the follower's, and its tests'.
//!
//! Every event of the table is first shown to be one the bus could carry: a
//! stored event, with the payload the bus registry names for its type. A
//! fixture that is no recorded event shows nothing of what the fold does with
//! one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};
use xynolog::channels::{
    Channel, ConversationRunEnded, ConversationRunStarted, ConversationToolReturned,
    ConversationToolsCalled, MarkAdded, MarkArchived, MarkBodyUpdated, MarkConversationNamed,
    MarkEntityTagAdded, MarkEntityTagRemoved, MarkRemoved, MarkUnarchived, Recorded, YieldCreated,
    YieldTurnAdded,
};
use xynolog::protocol_data::{
    WeaverFoldCasesCasesItem as Case, WeaverFoldCasesConversationsItem as ConversationStated,
    WeaverFoldCasesGraph, WeaverFoldCasesTurnsItem as TurnStated, weaver_fold_cases,
};
use xynolog::read_as;
use xynolog::types::{Annotation, ConversationId, ResourceDescriptor, StoredEventResponse};
use xynolog_core::streams::StreamName;
use xynolog_graph::store::{GraphDatabase, GraphReader, ResourceQuery};
use xynolog_graph_drivers::memory::MemoryGraphDatabase;
use xynolog_service::follower::log_of;
use xynolog_weaver_follow::apply::{Unapplied, apply};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

/// A value as JSON: a part of the table as it is in the table, or what is
/// read of it as the wire writes it.
fn written<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("it writes as JSON")
}

fn table() -> Vec<Case> {
    let table = weaver_fold_cases(&protocol()).expect("the fold table is read as its type");
    assert!(
        table.cases.len() >= 22,
        "the fold table has fewer cases than it did: a gate that runs less passes on silence"
    );
    table.cases
}

fn stored(given: &Value) -> StoredEventResponse {
    read_as(given.clone()).unwrap_or_else(|unread| panic!("{given} is no stored event: {unread}"))
}

/// A recorded event's own payload, read as its channel's event, as the wire
/// writes that.
fn own<C: Recorded>(event: &StoredEventResponse) -> Value
where
    C::Event: Serialize,
{
    let read: C::Event = read_as(Value::Object(event.payload.clone())).unwrap_or_else(|unread| {
        panic!(
            "the payload of {} {} is not {}'s: {unread}",
            event.r#type,
            event.id,
            C::NAME
        )
    });
    written(&read)
}

fn named<'a>(thing: &'a Value, member: &str) -> &'a str {
    thing[member]
        .as_str()
        .unwrap_or_else(|| panic!("{thing} names no {member}"))
}

/// A graph in one order, so that two that hold the same things are equal:
/// resources by id, a resource's entity types by name, annotations by id,
/// conversations by id, a conversation's turns by id and the texts given in it
/// by id. The table states each of them as a set.
fn ordered(
    resources: &[Value],
    annotations: &[Value],
    mut conversations: Vec<ConversationStated>,
) -> Value {
    let mut resources = resources.to_vec();
    for resource in &mut resources {
        if let Some(Value::Array(entity_types)) = resource.get_mut("entityTypes") {
            entity_types.sort_by(|one, other| one.as_str().cmp(&other.as_str()));
        }
    }
    resources.sort_by(|one, other| named(one, "@id").cmp(named(other, "@id")));
    let mut annotations = annotations.to_vec();
    annotations.sort_by(|one, other| named(one, "id").cmp(named(other, "id")));
    for conversation in &mut conversations {
        conversation
            .turns
            .sort_by(|one, other| one.turn_id.cmp(&other.turn_id));
        conversation.given.sort();
    }
    conversations.sort_by(|one, other| one.conversation_id.cmp(&other.conversation_id));
    json!({
        "resources": resources,
        "annotations": annotations,
        "conversations": conversations,
    })
}

/// What the graph holds of a conversation, as the table states one; `None`
/// where it holds none of its id.
async fn conversation(
    graph: &MemoryGraphDatabase,
    conversation_id: &ConversationId,
) -> Option<ConversationStated> {
    let held = graph
        .get_conversation(conversation_id)
        .await
        .expect("the graph answers a conversation it holds")?;
    let turns = held.turns.into_iter().map(|(turn_id, turn)| TurnStated {
        turn_id: turn_id.into(),
        prior_turn_id: turn.prior_turn_id.map(String::from),
        resource_id: turn.resource_id.into(),
    });
    Some(ConversationStated {
        conversation_id: conversation_id.to_string(),
        created: held.created,
        turns: turns.collect(),
        given: held.given.into_iter().map(String::from).collect(),
    })
}

/// What the graph holds, as the table states a graph: every resource, and
/// the annotations on each, as the wire writes them.
async fn held(graph: &MemoryGraphDatabase) -> (Vec<Value>, Vec<Value>) {
    let every = ResourceQuery {
        entity_types: Vec::new(),
        search: None,
        archived: None,
        offset: 0,
        limit: usize::MAX,
    };
    let listing = graph
        .list_resources(&every)
        .await
        .expect("the graph lists what it holds");
    let mut annotations = Vec::new();
    for resource in &listing.resources {
        let on_it = graph
            .get_resource_annotations(&resource.id)
            .await
            .expect("the graph answers the annotations on a resource it holds");
        annotations.extend(on_it.iter().map(written));
    }
    (listing.resources.iter().map(written).collect(), annotations)
}

/// What folding a history into an empty graph leaves, as the table states a
/// case's outcome: the graph, how many of its events were refused, and how
/// far each resource's log was taken. An event that stops its resource's log
/// stops the case.
async fn folded(history: &[Value]) -> Result<Value, String> {
    let graph = MemoryGraphDatabase::new();
    graph.connect().await.expect("there is nothing to reach");
    let mut refused = 0;
    let mut applied: BTreeMap<String, u64> = BTreeMap::new();
    let mut conversations: BTreeSet<ConversationId> = BTreeSet::new();
    for given in history {
        let event = stored(given);
        let said = format!("{} {}", event.r#type, event.id);
        match apply(&graph, &event).await {
            Ok(()) => {}
            Err(Unapplied::Refused(_)) => refused += 1,
            Err(stopped) => return Err(format!("{said} stopped its log: {stopped}")),
        }
        match log_of(&event).unwrap_or_else(|none| panic!("{said} is of no log: {none}")) {
            StreamName::Resource(id) => {
                let taken = applied
                    .entry(id.into())
                    .or_insert(event.metadata.sequence_number);
                *taken = (*taken).max(event.metadata.sequence_number);
            }
            // How far its log was taken the table does not state: nothing signals it.
            StreamName::Conversation(id) => {
                conversations.insert(id);
            }
            log @ (StreamName::Vocabulary | StreamName::Principal(_)) => {
                panic!("{said} is of {log:?}, which the Weaver does not follow")
            }
        }
    }
    let (resources, annotations) = held(&graph).await;
    let mut in_graph = Vec::new();
    for id in &conversations {
        in_graph.extend(conversation(&graph, id).await);
    }
    Ok(json!({
        "graph": ordered(&resources, &annotations, in_graph),
        "refused": refused,
        "applied": applied,
    }))
}

#[test]
fn every_event_of_the_table_is_one_the_bus_could_carry_and_every_graph_one_the_spec_allows() {
    for case in table() {
        for given in &case.history {
            let event = stored(given);
            assert_eq!(
                written(&event),
                *given,
                "{} {} is not written back as the table states it",
                event.r#type,
                event.id
            );
            let own = match event.r#type.as_str() {
                YieldCreated::NAME => own::<YieldCreated>(&event),
                MarkArchived::NAME => own::<MarkArchived>(&event),
                MarkUnarchived::NAME => own::<MarkUnarchived>(&event),
                MarkAdded::NAME => own::<MarkAdded>(&event),
                MarkRemoved::NAME => own::<MarkRemoved>(&event),
                MarkBodyUpdated::NAME => own::<MarkBodyUpdated>(&event),
                MarkEntityTagAdded::NAME => own::<MarkEntityTagAdded>(&event),
                MarkEntityTagRemoved::NAME => own::<MarkEntityTagRemoved>(&event),
                YieldTurnAdded::NAME => own::<YieldTurnAdded>(&event),
                MarkConversationNamed::NAME => own::<MarkConversationNamed>(&event),
                ConversationRunStarted::NAME => own::<ConversationRunStarted>(&event),
                ConversationToolsCalled::NAME => own::<ConversationToolsCalled>(&event),
                ConversationToolReturned::NAME => own::<ConversationToolReturned>(&event),
                ConversationRunEnded::NAME => own::<ConversationRunEnded>(&event),
                other => panic!(
                    "{} is {other}, which is no event of the logs the Weaver follows here",
                    event.id
                ),
            };
            assert_eq!(
                own,
                Value::Object(event.payload.clone()),
                "the payload of {} {} is not written back as the table states it",
                event.r#type,
                event.id
            );
        }
        for resource in &case.graph.resources {
            let read: ResourceDescriptor = read_as(resource.clone())
                .unwrap_or_else(|unread| panic!("{resource} is no resource: {unread}"));
            assert_eq!(written(&read), *resource, "{}", case.why);
        }
        for annotation in &case.graph.annotations {
            let read: Annotation = read_as(annotation.clone())
                .unwrap_or_else(|unread| panic!("{annotation} is no annotation: {unread}"));
            assert_eq!(written(&read), *annotation, "{}", case.why);
        }
    }
}

#[tokio::test]
async fn a_history_leaves_the_graph_the_table_states_refuses_what_it_states_and_takes_each_log_to_its_end()
 {
    let mut differ = Vec::new();
    for Case {
        why,
        history,
        graph:
            WeaverFoldCasesGraph {
                resources,
                annotations,
                conversations,
            },
        applied,
        refused,
    } in table()
    {
        let stated = json!({
            "graph": ordered(&resources, &annotations, conversations),
            // Stated where there are any.
            "refused": refused.unwrap_or(0),
            "applied": applied,
        });
        match folded(&history).await {
            Ok(left) if left == stated => {}
            Ok(left) => differ.push(format!("{why}\n  folded: {left}\n  stated: {stated}")),
            Err(stopped) => differ.push(format!("{why}\n  {stopped}")),
        }
    }
    assert!(
        differ.is_empty(),
        "{} cases are not folded as the table states:\n\n{}",
        differ.len(),
        differ.join("\n\n")
    );
}
