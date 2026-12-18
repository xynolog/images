//! The Weaver's fold, held to Protocol's `specs/src/weaver/fold-cases.json`.
//!
//! The table is the one every implementation of the Weaver runs: a case is a
//! history of recorded events and the graph it must leave, so the rule of
//! each event is stated once and not once for each language.
//!
//! A case's history is folded here event by event, in the order it is
//! delivered, into the graph in memory of `xynolog-graph-drivers`, the store
//! Protocol's store table holds: what the fold asks to see is read from it,
//! and what the fold answers is written to it. Of what the table states of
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

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};
use xynolog::channels::{
    Channel, MarkAdded, MarkArchived, MarkBodyUpdated, MarkEntityTagAdded, MarkEntityTagRemoved,
    MarkRemoved, MarkUnarchived, Recorded, YieldCreated,
};
use xynolog::protocol_data::{
    WeaverFoldCasesCasesItem as Case, WeaverFoldCasesGraph, weaver_fold_cases,
};
use xynolog::read_as;
use xynolog::types::{Annotation, ResourceDescriptor, StoredEventResponse};
use xynolog_graph::store::{GraphDatabase, GraphError, GraphReader, ResourceQuery};
use xynolog_graph_drivers::memory::MemoryGraphDatabase;
use xynolog_weaver_follow::fold::{Become, Fold, Unfolded, Write, fold};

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
        table.cases.len() >= 19,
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
/// resources by id, a resource's entity types by name, and annotations by
/// id. The table states each of them as a set.
fn ordered(resources: &[Value], annotations: &[Value]) -> Value {
    let mut resources = resources.to_vec();
    for resource in &mut resources {
        if let Some(Value::Array(entity_types)) = resource.get_mut("entityTypes") {
            entity_types.sort_by(|one, other| one.as_str().cmp(&other.as_str()));
        }
    }
    resources.sort_by(|one, other| named(one, "@id").cmp(named(other, "@id")));
    let mut annotations = annotations.to_vec();
    annotations.sort_by(|one, other| named(one, "id").cmp(named(other, "id")));
    json!({"resources": resources, "annotations": annotations})
}

/// Write what the fold answers, in the store's own terms.
async fn write(graph: &MemoryGraphDatabase, write: Write) -> Result<(), GraphError> {
    match write {
        Write::StoreResource(resource) => graph.create_resource(&resource).await.map(drop),
        Write::ChangeResource(resource_id, change) => {
            graph.update_resource(&resource_id, &change).await.map(drop)
        }
        Write::StoreAnnotation(annotation) => graph.create_annotation(&annotation).await.map(drop),
        Write::UpdateAnnotation(annotation_id, updates) => graph
            .update_annotation(&annotation_id, &updates)
            .await
            .map(drop),
        Write::DeleteAnnotation(annotation_id) => graph.delete_annotation(&annotation_id).await,
    }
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
    for given in history {
        let event = stored(given);
        let said = format!("{} {}", event.r#type, event.id);
        let unread = |unread: GraphError| {
            format!("{said} stopped its log: the graph was not read: {unread}")
        };
        let answered = match fold(&event) {
            Ok(Fold::Now(answer)) => Ok(answer),
            Ok(Fold::OnAnnotation(annotation_id, annotated)) => {
                let held = graph.get_annotation(&annotation_id).await.map_err(unread)?;
                annotated.given(held.as_ref()).map_err(Unfolded::Refused)
            }
            Ok(Fold::OnResource(resource_id, tagged)) => {
                let held = graph.get_resource(&resource_id).await.map_err(unread)?;
                Ok(tagged.given(held.as_ref()))
            }
            Err(unfolded) => Err(unfolded),
        };
        match answered {
            Ok(Become::Written(answer)) => write(&graph, answer).await.map_err(|refusal| {
                format!("{said} stopped its log: the graph refused what the fold wrote: {refusal}")
            })?,
            Ok(Become::AsItIs | Become::PassedBy) => {}
            Err(Unfolded::Refused(_)) => refused += 1,
            Err(Unfolded::Unread(unread)) => {
                return Err(format!(
                    "{said} stopped its log: the fold could not read it: {unread}"
                ));
            }
        }
        let log = event
            .resource_id
            .as_ref()
            .unwrap_or_else(|| panic!("{said} names no resource whose log it is of"));
        let taken = applied
            .entry(log.as_str().to_owned())
            .or_insert(event.metadata.sequence_number);
        *taken = (*taken).max(event.metadata.sequence_number);
    }
    let (resources, annotations) = held(&graph).await;
    Ok(json!({
        "graph": ordered(&resources, &annotations),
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
                other => panic!(
                    "{} is {other}, which is no event the fold applies",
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
        graph: WeaverFoldCasesGraph {
            resources,
            annotations,
        },
        applied,
        refused,
    } in table()
    {
        let stated = json!({
            "graph": ordered(&resources, &annotations),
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
