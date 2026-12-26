//! The Weaver's rules, held over histories nobody wrote.
//!
//! `fold_cases.rs` holds each rule of the fold to a history someone thought
//! to write. These hold what is to be so of every history, and of every way
//! the bus can deliver one: proptest makes the histories, and shrinks one
//! that fails to the least that still does.
//!
//! A history here is well formed, as a record is: a resource's first event is
//! its `yield:created` and a conversation's its first turn, a log's sequence
//! numbers rise by one, an annotation is on one resource for good, and a turn
//! comes after one its conversation has. A delivery of it keeps each log's
//! events in their order and mixes the logs' in any, and delivers some events
//! a second time, at once or after later ones, as a stream that is resumed
//! does.
//!
//! The graph is held to two things. The first is the record's views, which
//! the rig folds from the record in the order it was recorded: a delivery in
//! another order, with events delivered twice, must leave the same graph. The
//! second is a fold written here, which shares nothing with the Weaver's and
//! reads less of each event: which resources there are, whether each is
//! archived, its entity types, which annotations are on it, and the one link
//! each holds, the last one added; and of each conversation, when it began,
//! what each turn comes after and has for its message, and what it was given.
//! A fold that agrees with itself and is wrong is caught by the second.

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
    Lasting, Rig, added, annotations_on, archived, at, body_updated, conversation_in,
    conversation_named, created, link, log_of_conversation, log_of_resource, removed, resources_of,
    run_started, summary, tag, tagged, turn_added, unarchived, untagged,
};

const RESOURCES: [&str; 3] = ["res-a", "res-b", "res-c"];
const CONVERSATIONS: [&str; 2] = ["c-1", "c-2"];
const ENTITY_TYPES: [&str; 3] = ["Place", "County", "River"];

/// The most events a log has after its first.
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

/// What a recorded event says happened to its resource or in its
/// conversation, as the reference fold reads it.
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
    TurnAdded {
        turn: String,
        prior: Option<String>,
        message: &'static str,
        at: String,
    },
    /// The texts a run's model was given.
    RunStarted(Vec<&'static str>),
    /// The conversation was named, which is not the graph's.
    Named,
}

/// What an event's log is of.
#[derive(Debug, Clone, Copy)]
enum Of {
    Resource(&'static str),
    Conversation(&'static str),
}

impl Of {
    fn log(self) -> StreamName {
        match self {
            Of::Resource(resource) => log_of_resource(resource),
            Of::Conversation(conversation) => log_of_conversation(conversation),
        }
    }
}

/// One recorded event, and what the reference fold reads of it.
#[derive(Debug, Clone)]
struct Step {
    of: Of,
    sequence: u64,
    happened: Happened,
    /// The event, as the record holds it and the bus carries it.
    recorded: Value,
}

#[derive(Debug, Clone)]
struct History {
    /// Every event, with each log's in the order they were recorded.
    recorded: Vec<Step>,
    /// What the bus delivers of them.
    delivered: Vec<Step>,
}

impl History {
    /// The sequence number of the last event of each log.
    fn last(&self) -> BTreeMap<StreamName, u64> {
        self.recorded
            .iter()
            .map(|step| (step.of.log(), step.sequence))
            .collect()
    }

    /// The same, of each resource's log.
    fn last_of_resources(&self) -> BTreeMap<StreamName, u64> {
        let mut last = self.last();
        last.retain(|log, _| matches!(log, StreamName::Resource(_)));
        last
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

/// When the event at `sequence` was recorded, where what it does is dated by
/// that.
fn recorded_at(sequence: u64) -> String {
    format!("2020-03-05T00:00:{sequence:02}.000Z")
}

fn first(resource: &'static str, entity_types: &[&'static str]) -> Step {
    Step {
        of: Of::Resource(resource),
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
                at(updated, &recorded_at(sequence)),
            )
        }
    };
    Step {
        of: Of::Resource(resource),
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

/// Everything an event of a conversation could be made of.
#[derive(Debug, Clone)]
struct DrawnMoment {
    kind: Pick,
    /// The turn another comes after, or that a run answers; a turn comes
    /// after none where `begins`.
    prior: Pick,
    begins: bool,
    message: &'static str,
    given: Vec<&'static str>,
}

fn drawn_moment() -> impl Strategy<Value = DrawnMoment> {
    (
        any::<Pick>(),
        any::<Pick>(),
        prop::bool::weighted(0.2),
        select(&RESOURCES[..]),
        subsequence(&RESOURCES[..], 0..=2).prop_shuffle(),
    )
        .prop_map(|(kind, prior, begins, message, given)| DrawnMoment {
            kind,
            prior,
            begins,
            message,
            given,
        })
}

/// The log of a conversation, whose first event is its first turn.
fn conversation_log((conversation, moments): (&'static str, Vec<DrawnMoment>)) -> Vec<Step> {
    let mut turns: Vec<String> = Vec::new();
    (1..)
        .zip(moments)
        .map(|(sequence, drawn)| {
            let kind = if turns.is_empty() {
                0
            } else {
                drawn.kind.index(3)
            };
            let (happened, recorded) = match kind {
                0 => {
                    let begins = drawn.begins || turns.is_empty();
                    let prior = (!begins).then(|| drawn.prior.get(&turns).clone());
                    let turn = format!("t-{sequence}");
                    turns.push(turn.clone());
                    let recorded = turn_added(
                        conversation,
                        sequence,
                        &turn,
                        prior.as_deref(),
                        drawn.message,
                    );
                    let when = recorded_at(sequence);
                    let recorded = at(recorded, &when);
                    let happened = Happened::TurnAdded {
                        turn,
                        prior,
                        message: drawn.message,
                        at: when,
                    };
                    (happened, recorded)
                }
                1 => {
                    let answered = drawn.prior.get(&turns);
                    let recorded = run_started(conversation, sequence, answered, &drawn.given);
                    (Happened::RunStarted(drawn.given), recorded)
                }
                _ => (Happened::Named, conversation_named(conversation, sequence)),
            };
            Step {
                of: Of::Conversation(conversation),
                sequence,
                happened,
                recorded,
            }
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
    let conversation = |conversation: &'static str| {
        let moments = prop::collection::vec(drawn_moment(), 1..=MOST_AFTER_THE_FIRST + 1);
        (Just(conversation), moments)
    };
    let resources = subsequence(&RESOURCES[..], 1..=RESOURCES.len())
        .prop_flat_map(move |resources| resources.into_iter().map(log).collect::<Vec<_>>())
        .prop_map(logs);
    let conversations = subsequence(&CONVERSATIONS[..], 0..=CONVERSATIONS.len())
        .prop_flat_map(move |named| named.into_iter().map(conversation).collect::<Vec<_>>())
        .prop_map(|drawn| drawn.into_iter().map(conversation_log).collect());
    (resources, conversations)
        .prop_map(|(resources, conversations): (_, Vec<Vec<Step>>)| {
            [resources, conversations].concat()
        })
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
        of: Of::Resource("res-a"),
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
            at(updated, &recorded_at(sequence)),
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

/// What a graph holds of a conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct HeldConversation {
    began: String,
    /// Each turn, with the one it comes after and its message.
    turns: BTreeMap<String, (Option<String>, String)>,
    given: BTreeSet<String>,
}

/// Every resource a graph holds, and every conversation, by its id.
type Graph = (BTreeMap<String, Held>, BTreeMap<String, HeldConversation>);

/// What a graph is to hold after these events. It shares nothing with the
/// Weaver's fold.
fn folded(steps: &[Step]) -> Graph {
    let (mut resources, mut conversations) = Graph::default();
    for step in steps {
        match step.of {
            Of::Resource(resource) => fold_in(
                resources.entry(resource.to_owned()).or_default(),
                &step.happened,
            ),
            Of::Conversation(conversation) => fold_in_conversation(
                conversations.entry(conversation.to_owned()).or_default(),
                &step.happened,
            ),
        }
    }
    (resources, conversations)
}

fn fold_in_conversation(conversation: &mut HeldConversation, happened: &Happened) {
    match happened {
        Happened::TurnAdded {
            turn,
            prior,
            message,
            at,
        } => {
            if conversation.turns.is_empty() {
                conversation.began.clone_from(at);
            }
            let held = (prior.clone(), (*message).to_owned());
            conversation.turns.insert(turn.clone(), held);
        }
        Happened::RunStarted(given) => {
            let given = given.iter().map(ToString::to_string);
            conversation.given.extend(given);
        }
        Happened::Named => {}
        other => unreachable!("{other:?} is no event of a conversation"),
    }
}

fn fold_in(resource: &mut Held, happened: &Happened) {
    match happened {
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
                return;
            };
            for (op, to) in links {
                match op {
                    Op::Add => *linked = vec![(*to).to_owned()],
                    Op::Remove => linked.retain(|linked| linked != to),
                }
            }
        }
        other => unreachable!("{other:?} is no event of a resource"),
    }
}

/// What the Weaver's graph holds, read as the reference states it.
async fn held(rig: &Rig) -> Graph {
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
    let mut conversations = BTreeMap::new();
    for id in rig.world.conversations() {
        let Some(held) = conversation_in(graph, &id).await else {
            continue;
        };
        let turns = held.turns.into_iter().map(|(turn, held)| {
            let prior = held.prior_turn_id.map(String::from);
            (turn.into(), (prior, held.resource_id.into()))
        });
        let held = HeldConversation {
            began: held.created,
            turns: turns.collect(),
            given: held.given.into_iter().map(String::from).collect(),
        };
        conversations.insert(id.into(), held);
    }
    (resources, conversations)
}

/// The Weaver took every event, to the last of each log, and refused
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
    let resources = history.last_of_resources().len();
    xynolog::types::WeaverHealthReconcileSummary {
        conversations_checked: (history.last().len() - resources) as u64,
        ..summary(resources as u64, 0, 0, 0, 0)
    }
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
            // How far each resource's log was taken was signalled as it rose, to its last event and never back, and
            // nothing of a conversation's.
            let signalled = rig.signalled();
            let last =
                signalled.iter().map(|(resource, marks)| (log_of_resource(resource), marks[marks.len() - 1]));
            assert_eq!(last.collect::<BTreeMap<_, _>>(), history.last_of_resources());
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
