//! The Weaver's rules, held over histories nobody wrote.
//!
//! `fold_cases.rs` holds each rule of the fold to a history someone thought
//! to write. These hold what is to be so of every history, and of every way
//! the bus can deliver one: proptest makes the histories, and shrinks one
//! that fails to the least that still does.
//!
//! A history here is well formed, as a record is: a resource's first event is
//! its `yield:created`, its sequence numbers rise by one, and an annotation
//! is on one resource for good. A delivery of it keeps each resource's events
//! in their order and mixes the resources' in any, and delivers some events a
//! second time, at once or after later ones, as a stream that is resumed
//! does.
//!
//! The graph is held to two things. The first is the record's views, which
//! the rig folds from the record in the order it was recorded: a delivery in
//! another order, with events delivered twice, must leave the same graph. The
//! second is a fold written here, which shares nothing with the Weaver's and
//! reads less of each event: which resources there are, whether each is
//! archived, its entity types, which annotations are on it, and the one link
//! each holds, the last one added. A fold that agrees with itself and is
//! wrong is caught by the second.

mod rig;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use proptest::prelude::*;
use proptest::sample::{Index as Pick, select, subsequence};
use proptest::test_runner::Config;
use serde_json::{Value, json};
use xynolog::resources::resource_entity_types;
use xynolog_core::streams::StreamName;
use xynolog_service::follower::Cursors;

use rig::{
    Lasting, Rig, added, annotations_on, archived, at, body_updated, created, link,
    log_of_resource, removed, resources_of, summary, tag, tagged, unarchived, untagged,
};

const RESOURCES: [&str; 3] = ["res-a", "res-b", "res-c"];
const ENTITY_TYPES: [&str; 3] = ["Place", "County", "River"];

/// The most events a resource has after its first.
const MOST_AFTER_THE_FIRST: usize = 8;
/// The most events a delivery delivers again.
const MOST_DELIVERED_AGAIN: usize = 4;

/// What an update does with a body item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Add,
    Remove,
}

impl Op {
    fn as_str(self) -> &'static str {
        match self {
            Op::Add => "add",
            Op::Remove => "remove",
        }
    }
}

/// A body item: an entity tag, or a link to a resource.
#[derive(Debug, Clone, Copy)]
enum Item {
    Tag(&'static str),
    Link(&'static str),
}

impl Item {
    fn stated(self) -> Value {
        match self {
            Item::Tag(value) => tag(value),
            Item::Link(to) => link(to),
        }
    }
}

/// What a recorded event says happened to its resource, as the reference fold
/// reads it.
#[derive(Debug, Clone)]
enum Happened {
    Created(Vec<&'static str>),
    Archived,
    Unarchived,
    Tagged(&'static str),
    Untagged(&'static str),
    /// An annotation, and the resource its body links to.
    Added(String, Option<&'static str>),
    Removed(String),
    /// An annotation, and what was done to its link, in order.
    BodyUpdated(String, Vec<(Op, &'static str)>),
}

/// One recorded event, and what the reference fold reads of it.
#[derive(Debug, Clone)]
struct Step {
    resource: &'static str,
    sequence: u64,
    happened: Happened,
    /// The event, as the record holds it and the bus carries it.
    recorded: Value,
}

#[derive(Debug, Clone)]
struct History {
    /// Every event, with each resource's in the order they were recorded.
    recorded: Vec<Step>,
    /// What the bus delivers of them.
    delivered: Vec<Step>,
}

impl History {
    /// The sequence number of the last event of each resource's log.
    fn last(&self) -> BTreeMap<StreamName, u64> {
        self.recorded
            .iter()
            .map(|step| (log_of_resource(step.resource), step.sequence))
            .collect()
    }

    fn as_recorded(&self) -> Vec<Value> {
        self.recorded
            .iter()
            .map(|step| step.recorded.clone())
            .collect()
    }

    fn as_delivered(&self) -> Vec<Value> {
        self.delivered
            .iter()
            .map(|step| step.recorded.clone())
            .collect()
    }
}

// ── Histories ──────────────────────────────────────────────────────────

/// Everything an event after a resource's first could be made of. What it is
/// depends on the annotations the resource has had by then.
#[derive(Debug, Clone)]
struct Drawn {
    kind: Pick,
    entity_type: &'static str,
    /// Whether an annotation that is added is one added before.
    again: bool,
    annotation: Pick,
    tags: Vec<&'static str>,
    link: Option<&'static str>,
    operations: Vec<(Op, Item)>,
}

fn drawn_step() -> impl Strategy<Value = Drawn> {
    let item = prop_oneof![
        select(&ENTITY_TYPES[..]).prop_map(Item::Tag),
        select(&RESOURCES[..]).prop_map(Item::Link),
    ];
    let operation = (select(vec![Op::Add, Op::Remove]), item);
    (
        any::<Pick>(),
        select(&ENTITY_TYPES[..]),
        any::<bool>(),
        any::<Pick>(),
        subsequence(&ENTITY_TYPES[..], 0..=2).prop_shuffle(),
        prop::option::of(select(&RESOURCES[..])),
        prop::collection::vec(operation, 1..=3),
    )
        .prop_map(
            |(kind, entity_type, again, annotation, tags, link, operations)| Drawn {
                kind,
                entity_type,
                again,
                annotation,
                tags,
                link,
                operations,
            },
        )
}

/// When the body of an annotation was updated by the event at `sequence`.
fn updated_at(sequence: u64) -> String {
    format!("2020-03-05T00:00:{sequence:02}.000Z")
}

fn first(resource: &'static str, entity_types: &[&'static str]) -> Step {
    Step {
        resource,
        sequence: 1,
        happened: Happened::Created(entity_types.to_vec()),
        recorded: created(resource, entity_types),
    }
}

/// The event at `sequence` of a resource's log. `made` is every annotation
/// added to the resource so far, and is added to; `minted` is how many
/// annotations there are of every resource.
fn step(
    drawn: &Drawn,
    resource: &'static str,
    sequence: u64,
    made: &mut Vec<String>,
    minted: &mut usize,
) -> Step {
    let entity_type = drawn.entity_type;
    // Only a resource that has had an annotation has one removed, or updated.
    let kinds = if made.is_empty() { 5 } else { 7 };
    let (happened, recorded) = match drawn.kind.index(kinds) {
        0 => (Happened::Archived, archived(resource, sequence)),
        1 => (Happened::Unarchived, unarchived(resource, sequence)),
        2 => (
            Happened::Tagged(entity_type),
            tagged(resource, sequence, entity_type),
        ),
        3 => (
            Happened::Untagged(entity_type),
            untagged(resource, sequence, entity_type),
        ),
        4 => {
            // One made before, which is added again, or a new one.
            let annotation = if drawn.again && !made.is_empty() {
                drawn.annotation.get(made).clone()
            } else {
                *minted += 1;
                let new = format!("ann-{minted}");
                made.push(new.clone());
                new
            };
            let tags = drawn.tags.iter().map(|value| tag(value));
            let body: Vec<Value> = tags.chain(drawn.link.map(link)).collect();
            let recorded = added(resource, sequence, &annotation, &body);
            (Happened::Added(annotation, drawn.link), recorded)
        }
        5 => {
            let annotation = drawn.annotation.get(made).clone();
            let recorded = removed(resource, sequence, &annotation);
            (Happened::Removed(annotation), recorded)
        }
        _ => {
            let annotation = drawn.annotation.get(made).clone();
            let operations: Vec<Value> = drawn
                .operations
                .iter()
                .map(|(op, item)| json!({"op": op.as_str(), "item": item.stated()}))
                .collect();
            let links = drawn
                .operations
                .iter()
                .filter_map(|(op, item)| match item {
                    Item::Link(to) => Some((*op, *to)),
                    Item::Tag(_) => None,
                })
                .collect();
            let updated = body_updated(resource, sequence, &annotation, &operations);
            (
                Happened::BodyUpdated(annotation, links),
                at(updated, &updated_at(sequence)),
            )
        }
    };
    Step {
        resource,
        sequence,
        happened,
        recorded,
    }
}

/// What is drawn of a resource: which, the entity types it starts with, and
/// what its later events are made of.
type DrawnLog = (&'static str, Vec<&'static str>, Vec<Drawn>);

fn logs(drawn: Vec<DrawnLog>) -> Vec<Vec<Step>> {
    let mut minted = 0;
    drawn
        .into_iter()
        .map(|(resource, entity_types, later)| {
            let mut made = Vec::new();
            let mut log = vec![first(resource, &entity_types)];
            for (sequence, drawn) in (2..).zip(&later) {
                log.push(step(drawn, resource, sequence, &mut made, &mut minted));
            }
            log
        })
        .collect()
}

fn histories() -> impl Strategy<Value = History> {
    let log = |resource: &'static str| {
        (
            Just(resource),
            subsequence(&ENTITY_TYPES[..], 0..=ENTITY_TYPES.len()).prop_shuffle(),
            prop::collection::vec(drawn_step(), 0..=MOST_AFTER_THE_FIRST),
        )
    };
    subsequence(&RESOURCES[..], 1..=RESOURCES.len())
        .prop_flat_map(move |resources| resources.into_iter().map(log).collect::<Vec<_>>())
        .prop_map(logs)
        .prop_flat_map(|logs| {
            // Which log each delivery is taken from: every log's events in their order, and the logs' in any.
            let turns: Vec<usize> = logs
                .iter()
                .enumerate()
                .flat_map(|(index, log)| vec![index; log.len()])
                .collect();
            let again = (any::<Pick>(), any::<Pick>());
            (
                Just(logs),
                Just(turns).prop_shuffle(),
                prop::collection::vec(again, 0..=MOST_DELIVERED_AGAIN),
            )
        })
        .prop_map(|(logs, turns, again)| {
            let mut waiting: Vec<_> = logs.iter().map(|log| log.iter()).collect();
            let mut delivered: Vec<Step> = turns
                .into_iter()
                .map(|index| waiting[index].next().expect("a turn for each event"))
                .cloned()
                .collect();
            for (which, after) in again {
                // An event already delivered is delivered again: next, or after any number of later ones.
                let which = which.index(delivered.len());
                let place = which + 1 + after.index(delivered.len() - which);
                delivered.insert(place, delivered[which].clone());
            }
            History {
                recorded: logs.concat(),
                delivered,
            }
        })
}

/// A reference bound to res-a, then bound again to res-b, whose earlier link
/// is then removed: nothing is left to remove, and the reference keeps res-b.
/// A Weaver that keeps no cursors applies it all a second time over the graph
/// it left.
fn rebound() -> History {
    let of = |sequence, happened, recorded| Step {
        resource: "res-a",
        sequence,
        happened,
        recorded,
    };
    let relinked = |sequence, op: Op, to| {
        let operation = json!({"op": op.as_str(), "item": link(to)});
        let updated = body_updated("res-a", sequence, "ann-1", &[operation]);
        of(
            sequence,
            Happened::BodyUpdated("ann-1".to_owned(), vec![(op, to)]),
            at(updated, &updated_at(sequence)),
        )
    };
    let steps = vec![
        first("res-a", &[]),
        of(
            2,
            Happened::Added("ann-1".to_owned(), Some("res-a")),
            added("res-a", 2, "ann-1", &[link("res-a")]),
        ),
        of(3, Happened::Archived, archived("res-a", 3)),
        of(4, Happened::Archived, archived("res-a", 4)),
        relinked(5, Op::Add, "res-b"),
        relinked(6, Op::Remove, "res-a"),
    ];
    History {
        recorded: steps.clone(),
        delivered: steps,
    }
}

// ── What a graph is to hold ────────────────────────────────────────────

/// What a graph holds of a resource, as far as the reference reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Held {
    archived: bool,
    entity_types: BTreeSet<String>,
    /// The annotations on it, each with the resources its links are to.
    annotations: BTreeMap<String, Vec<String>>,
}

/// What a graph is to hold after these events. It shares nothing with the
/// Weaver's fold.
fn folded(steps: &[Step]) -> BTreeMap<String, Held> {
    let mut graph: BTreeMap<String, Held> = BTreeMap::new();
    for step in steps {
        let resource = graph.entry(step.resource.to_owned()).or_default();
        match &step.happened {
            Happened::Created(entity_types) => {
                resource.entity_types = entity_types.iter().map(ToString::to_string).collect();
            }
            Happened::Archived => resource.archived = true,
            Happened::Unarchived => resource.archived = false,
            Happened::Tagged(entity_type) => {
                resource.entity_types.insert((*entity_type).to_owned());
            }
            Happened::Untagged(entity_type) => {
                resource.entity_types.remove(*entity_type);
            }
            Happened::Added(annotation, to) => {
                // An annotation added again while it is on the resource keeps the body it has.
                let links = || to.iter().map(ToString::to_string).collect();
                resource
                    .annotations
                    .entry(annotation.clone())
                    .or_insert_with(links);
            }
            Happened::Removed(annotation) => {
                resource.annotations.remove(annotation);
            }
            Happened::BodyUpdated(annotation, links) => {
                // An update of an annotation that is not on the resource is passed by.
                let Some(linked) = resource.annotations.get_mut(annotation) else {
                    continue;
                };
                for (op, to) in links {
                    match op {
                        Op::Add => *linked = vec![(*to).to_owned()],
                        Op::Remove => linked.retain(|linked| linked != to),
                    }
                }
            }
        }
    }
    graph
}

/// What the Weaver's graph holds, read as the reference states it.
async fn held(rig: &Rig) -> BTreeMap<String, Held> {
    let graph = &rig.graph.memory;
    let mut resources = BTreeMap::new();
    for resource in resources_of(graph).await {
        let annotations = annotations_on(graph, &resource.id).await;
        let annotations = annotations.iter().map(|annotation| {
            let stated = json!(annotation);
            let items = match &stated["body"] {
                Value::Null => Vec::new(),
                Value::Array(items) => items.clone(),
                one => vec![one.clone()],
            };
            let links = items
                .iter()
                .filter(|item| item["type"] == "SpecificResource");
            let links = links.map(|link| link["source"].as_str().expect("a resource").to_owned());
            (annotation.id.as_str().to_owned(), links.collect())
        });
        let held = Held {
            archived: resource.archived == Some(true),
            entity_types: resource_entity_types(&resource).iter().cloned().collect(),
            annotations: annotations.collect(),
        };
        resources.insert(resource.id.as_str().to_owned(), held);
    }
    resources
}

/// The Weaver took every event, to the last of each resource, and refused
/// none; and its graph is the views' and the reference's.
async fn as_the_record_says(rig: &Rig, history: &History) {
    let following = rig.health().following;
    assert_eq!((following.refused, following.stopped), (0, 0));
    assert_eq!(rig.applied(), history.last());
    rig.same_as_the_views().await;
    assert_eq!(held(rig).await, folded(&history.recorded));
}

/// A Weaver that has followed a history as it was delivered.
async fn followed(history: &History) -> Rig {
    let rig = Rig::start().await;
    rig.world.recorded(&history.as_recorded()).await;
    rig.deliver(&history.as_delivered());
    rig.settled().await;
    rig
}

/// What the reconcile of a Weaver's start comes to where nothing is
/// divergent.
fn nothing_divergent(history: &History) -> xynolog::types::WeaverHealthReconcileSummary {
    summary(history.last().len() as u64, 0, 0, 0, 0)
}

async fn a_second_life_that_kept_nothing(history: &History) {
    let first = followed(history).await;

    // A second life of it, over the same graph, with no cursors from the first: as a new container has. Its start
    // sweeps the record, and takes every log from its first event again.
    let lasting: Lasting = first.stop().await.with_no_cursors();
    let second = Rig::start_on(lasting).await;
    as_the_record_says(&second, history).await;
    assert_eq!(second.reconciled(), nothing_divergent(history));
    second.stop().await;
}

/// Run a scenario to its end, on a clock of its own that is paused.
fn run(scenario: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .expect("a runtime starts")
        .block_on(scenario);
}

#[test]
fn a_reference_bound_again_and_applied_twice_over_keeps_the_later_link() {
    run(async { a_second_life_that_kept_nothing(&rebound()).await });
}

proptest! {
    // Every case runs a Weaver to rest several times over. And nothing is kept between runs, so a run reads no file a
    // run before it wrote.
    #![proptest_config(Config { cases: 50, failure_persistence: None, ..Config::default() })]

    #[test]
    fn however_a_history_is_delivered_the_graph_is_what_the_record_says(history in histories()) {
        run(async {
            let rig = followed(&history).await;

            as_the_record_says(&rig, &history).await;
            // How far each resource's log was taken was signalled as it rose, to its last event and never back.
            let signalled = rig.signalled();
            let last =
                signalled.iter().map(|(resource, marks)| (log_of_resource(resource), marks[marks.len() - 1]));
            assert_eq!(last.collect::<BTreeMap<_, _>>(), history.last());
            for marks in signalled.values() {
                assert!(marks.is_sorted_by(|one, next| one < next), "{marks:?}");
            }

            // And the Weaver's own check of the graph against the record, when it next starts, finds nothing to
            // repair in it.
            let again = Rig::start_on(rig.stop().await).await;
            assert_eq!(again.reconciled(), nothing_divergent(&history));
            assert_eq!(again.signalled(), BTreeMap::new());
            again.stop().await;
        });
    }

    #[test]
    fn a_rebuild_of_everything_leaves_the_graph_the_history_left(history in histories()) {
        run(async {
            let rig = followed(&history).await;

            rig.rebuild(None, "c-1");
            rig.settled().await;

            assert_eq!(rig.answered("weave:rebuild-ok"), ["c-1"]);
            as_the_record_says(&rig, &history).await;
            rig.stop().await;
        });
    }

    #[test]
    fn a_weaver_that_kept_nothing_applies_the_record_again_and_ends_with_the_same_graph(history in histories()) {
        run(async { a_second_life_that_kept_nothing(&history).await });
    }

    #[test]
    fn cursors_that_cover_what_the_graph_does_not_hold_are_put_right_by_the_next_start(
        history in histories(),
        taken in any::<Pick>(),
    ) {
        run(async {
            let recorded = history.as_recorded();
            let (taken, untaken) = recorded.split_at(taken.index(recorded.len()));
            let first = Rig::start().await;
            first.happened(taken).await;
            let lasting = first.stop().await;
            lasting.world.recorded(untaken).await;
            let cursors = Cursors::new(lasting.cursors.clone());
            cursors.keep(&history.last()).expect("the cursors are written");

            let second = Rig::start_on(lasting).await;

            let following = second.health().following;
            assert_eq!((following.refused, following.stopped), (0, 0));
            assert_eq!(second.applied(), history.last());
            // Not held to the views, which have a resource's entity types in an order: they are a set, and one that
            // differs in their order alone is not divergent.
            assert_eq!(held(&second).await, folded(&history.recorded));
            second.stop().await;
        });
    }
}
