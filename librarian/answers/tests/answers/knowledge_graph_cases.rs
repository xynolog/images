//! The knowledge graph built for one resource, held to Protocol's
//! `specs/src/librarian/knowledge-graph-cases.json`, and the waits no case
//! of it states.
//!
//! Time is tokio's paused clock, which moves only where everything waits, so
//! `waited` is exactly the time the build spent waiting.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;
use xynolog::protocol_data::{
    LibrarianKnowledgeGraphCasesCasesItem as Case,
    LibrarianKnowledgeGraphCasesConnectionsItem as StatedConnection,
    LibrarianKnowledgeGraphCasesFailsFails as Fails, LibrarianKnowledgeGraphCasesGraph,
    LibrarianKnowledgeGraphCasesResourceView as View, librarian_knowledge_graph_cases,
};
use xynolog::types::{Annotation, KnowledgeGraph, Motivation, ResourceDescriptor, ResourceId};
use xynolog_graph::store::{
    EntityTypeCount, GraphConnection, GraphError, GraphReader, Reference, ResourceListing,
    ResourceQuery,
};
use xynolog_librarian_answers::knowledge_graph::{Unbuilt, build_knowledge_graph};
use xynolog_librarian_answers::reads::Projection;
use xynolog_logging::testing::logging;

use crate::doubles::{Asked, Counted, HeldRecord, Signal, Weave, described, id};
use crate::table::{Verdicts, differs, holds, protocol, read, wire};

/// The graph store of a case. Each time it is asked for the resource it
/// gives the next of the answers stated, and it fails when asked once more,
/// or of a resource the case states nothing of.
struct StatedGraph {
    resource: ResourceId,
    answers: Vec<Option<ResourceDescriptor>>,
    given: AtomicUsize,
    annotations: Vec<Annotation>,
    /// What is connected to the resource and to each one further out, and
    /// what refers to it.
    around: BTreeMap<ResourceId, (Vec<GraphConnection>, Vec<Annotation>)>,
    connections_asked: Asked<ResourceId>,
    referring_asked: Asked<ResourceId>,
}

fn connections(stated: &[StatedConnection]) -> Vec<GraphConnection> {
    stated
        .iter()
        .map(|connection| GraphConnection {
            target_resource: read(&connection.resource),
            annotations: Vec::new(),
            bidirectional: connection.bidirectional,
        })
        .collect()
}

fn annotations(stated: &[Value]) -> Vec<Annotation> {
    stated.iter().map(read).collect()
}

impl StatedGraph {
    fn of(resource: &str, stated: &LibrarianKnowledgeGraphCasesGraph) -> StatedGraph {
        let mut around = BTreeMap::from([(
            id(resource),
            (
                connections(&stated.connections),
                annotations(&stated.referenced_by),
            ),
        )]);
        for (further, of_it) in stated.further.iter().flatten() {
            let answers = (
                connections(&of_it.connections),
                annotations(&of_it.referenced_by),
            );
            let beside = around.insert(id(further), answers);
            assert!(beside.is_none(), "{further} is stated twice");
        }
        StatedGraph {
            resource: id(resource),
            answers: stated
                .resource
                .iter()
                .map(|answer| answer.as_ref().map(read))
                .collect(),
            given: AtomicUsize::new(0),
            annotations: annotations(&stated.annotations),
            around,
            connections_asked: Asked::default(),
            referring_asked: Asked::default(),
        }
    }

    fn stated(
        &self,
        resource_id: &ResourceId,
    ) -> Result<&(Vec<GraphConnection>, Vec<Annotation>), GraphError> {
        self.around.get(resource_id).ok_or_else(|| {
            GraphError::Answered(format!("the case states nothing of {resource_id}"))
        })
    }
}

impl GraphReader for StatedGraph {
    async fn connect(&self) -> Result<(), GraphError> {
        Err(GraphError::Answered("a build does not connect".into()))
    }

    async fn disconnect(&self) -> Result<(), GraphError> {
        Err(GraphError::Answered("a build does not disconnect".into()))
    }

    async fn get_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceDescriptor>, GraphError> {
        assert_eq!(resource_id, &self.resource, "the description asked for");
        let ask = self.given.fetch_add(1, Ordering::SeqCst);
        self.answers
            .get(ask)
            .cloned()
            .ok_or_else(|| GraphError::Answered("asked more times than the case states".into()))
    }

    async fn list_resources(&self, _query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
        Err(GraphError::Answered("a build lists nothing".into()))
    }

    async fn get_resource_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<Annotation>, GraphError> {
        assert_eq!(resource_id, &self.resource, "the annotations asked for");
        Ok(self.annotations.clone())
    }

    async fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        motivation: Option<Motivation>,
    ) -> Result<Vec<Reference>, GraphError> {
        assert_eq!(motivation, None, "what refers to it is of every motivation");
        self.referring_asked.of(resource_id.clone()).await;
        let referring = self.stated(resource_id)?.1.iter().cloned();
        Ok(referring
            .map(|annotation| Reference::Annotation(Box::new(annotation)))
            .collect())
    }

    async fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<GraphConnection>, GraphError> {
        self.connections_asked.of(resource_id.clone()).await;
        Ok(self.stated(resource_id)?.0.clone())
    }

    async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
        Err(GraphError::Answered("a build counts nothing".into()))
    }
}

fn record_of(views: &BTreeMap<String, View>) -> HeldRecord {
    HeldRecord::of(views.iter().map(|(held_for, view)| {
        let resource: ResourceDescriptor = read(&view.resource);
        assert_eq!(resource.id, id(held_for), "a view is of what it is under");
        let last_sequence = u64::try_from(view.last_sequence).expect("a sequence counts from 0");
        (resource, last_sequence)
    }))
}

fn sorted(mut ids: Vec<ResourceId>) -> Vec<ResourceId> {
    ids.sort();
    ids
}

/// Run a build over what a case states, and say what is wrong with it.
async fn wrongs(
    resource: &str,
    depth: Option<i64>,
    stated: &LibrarianKnowledgeGraphCasesGraph,
    views: &BTreeMap<String, View>,
    applied: bool,
    waited: i64,
    outcome: Result<&Value, &Fails>,
) -> Vec<String> {
    let graph = StatedGraph::of(resource, stated);
    let counted = Counted::default();
    let signal = if applied {
        Signal::Applied
    } else {
        Signal::Never
    };
    let began = Instant::now();
    let built = build_knowledge_graph(
        &id(resource),
        depth.map_or(1, |depth| {
            u64::try_from(depth).expect("a depth counts from 1")
        }),
        &graph,
        &record_of(views),
        &Weave::of(signal),
        &counted,
    )
    .await;

    let mut wrong = Vec::new();
    let passed = i64::try_from(began.elapsed().as_millis()).expect("a wait is short");
    differs(&mut wrong, "waited", &passed, &waited);
    let asks = graph.given.load(Ordering::SeqCst);
    differs(
        &mut wrong,
        "asks of the resource",
        &asks,
        &stated.resource.len(),
    );
    let mut without = Vec::new();
    let mut asked_around = Vec::new();
    match (&built, outcome) {
        (Ok(built), Ok(stated)) => {
            differs(&mut wrong, "graph", &wire(built), stated);
            asked_around = sorted(graph.around.keys().cloned().collect());
        }
        (Err(Unbuilt::Unknown), Err(Fails::Unknown)) => {}
        (Err(Unbuilt::Behind(_)), Err(Fails::Behind)) => without.push(Projection::Graph),
        (built, stated) => wrong.push(format!("{built:?}, where the case states {stated:?}")),
    }
    differs(&mut wrong, "counted", &counted.all(), &without);
    for (what, asked) in [
        ("asked for connections", &graph.connections_asked),
        ("asked for what refers to it", &graph.referring_asked),
    ] {
        differs(&mut wrong, what, &sorted(asked.all()), &asked_around);
    }
    wrong
}

#[tokio::test(start_paused = true)]
async fn a_build_gives_the_graph_or_the_failure_the_table_states_after_the_wait_it_states() {
    let table =
        librarian_knowledge_graph_cases(&protocol()).expect("the table is read as its type");
    let mut whys = Vec::new();
    let mut verdicts = Verdicts::default();
    for case in &table.cases {
        let (why, wrong) = match case {
            Case::Answers(case) => {
                // A graph the bus could not carry cannot be read.
                read::<KnowledgeGraph>(&case.knowledge_graph);
                let wrong = wrongs(
                    &case.resource,
                    case.depth,
                    &case.graph,
                    &case.views,
                    case.applied,
                    case.waited,
                    Ok(&case.knowledge_graph),
                );
                (&case.why, wrong.await)
            }
            Case::Fails(case) => {
                let wrong = wrongs(
                    &case.resource,
                    case.depth,
                    &case.graph,
                    &case.views,
                    case.applied,
                    case.waited,
                    Err(&case.fails),
                );
                (&case.why, wrong.await)
            }
        };
        whys.push(why.as_str());
        verdicts.note(why, wrong);
    }
    holds(53, &whys);
    verdicts.given();
}

// ── What no case of the table states ──────────────────────────────────

/// A graph that answers `answers` of the main resource, one for each ask,
/// and holds nothing around it.
fn answering(answers: Vec<Option<ResourceDescriptor>>) -> StatedGraph {
    StatedGraph {
        resource: id("res-main"),
        answers,
        given: AtomicUsize::new(0),
        annotations: Vec::new(),
        around: BTreeMap::from([(id("res-main"), (Vec::new(), Vec::new()))]),
        connections_asked: Asked::default(),
        referring_asked: Asked::default(),
    }
}

#[tokio::test(start_paused = true)]
async fn the_signal_is_waited_for_at_the_sequence_number_of_the_resource_s_last_event() {
    let main = described("res-main", json!({"name": "Main"}));
    let graph = answering(vec![None, Some(main.clone())]);
    let weave = Weave::of(Signal::Applied);

    let built = build_knowledge_graph(
        &id("res-main"),
        1,
        &graph,
        &HeldRecord::of([(main, 4)]),
        &weave,
        &Counted::default(),
    )
    .await
    .expect("the graph comes to hold the resource");

    let alone = json!({
        "nodes": [{"id": "res-main", "type": "resource", "label": "Main", "entityTypes": []}],
        "edges": [],
    });
    assert_eq!(wire(&built), alone);
    let asked = (id("res-main"), 4, Duration::from_millis(500));
    assert_eq!(weave.asked.all(), [asked]);
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_fails_in_any_way_but_running_out_fails_the_build_and_the_store_is_not_asked_again()
 {
    let graph = answering(vec![None]);
    let counted = Counted::default();

    let failed = build_knowledge_graph(
        &id("res-main"),
        1,
        &graph,
        &HeldRecord::of([(described("res-main", json!({})), 7)]),
        &Weave::of(Signal::Fails("the fold is wedged")),
        &counted,
    )
    .await
    .expect_err("the wait failed");

    assert_eq!(failed.to_string(), "the fold is wedged");
    assert_eq!(graph.given.load(Ordering::SeqCst), 1);
    assert_eq!(counted.all(), []);
}

#[tokio::test(start_paused = true)]
async fn a_graph_that_stays_behind_is_waited_for_875_milliseconds_and_is_not_said_to_be_missing() {
    logging();
    let began = Instant::now();

    let failed = build_knowledge_graph(
        &id("res-main"),
        1,
        &answering(vec![None; 5]),
        &HeldRecord::of([(described("res-main", json!({})), 3)]),
        &Weave::of(Signal::Never),
        &Counted::default(),
    )
    .await
    .expect_err("the graph never holds the resource");

    assert_eq!(began.elapsed(), Duration::from_millis(875));
    assert_eq!(
        failed.to_string(),
        "The graph is behind the views for res-main: the views hold it and the graph does not \
         (the Weaver has not applied it yet; the resource is not missing)"
    );
}

#[tokio::test]
async fn a_record_that_cannot_be_read_fails_the_build_and_is_not_an_unknown_resource() {
    let record = HeldRecord {
        unread: vec![id("res-main")],
        ..HeldRecord::default()
    };
    let weave = Weave::of(Signal::Applied);

    let failed = build_knowledge_graph(
        &id("res-main"),
        1,
        &answering(vec![None]),
        &record,
        &weave,
        &Counted::default(),
    )
    .await
    .expect_err("the record could not be read");

    assert!(matches!(failed, Unbuilt::Record(_)), "{failed:?}");
    assert_eq!(weave.asked.all(), []);
}

#[tokio::test]
async fn a_depth_less_than_1_or_more_than_3_is_refused_and_nothing_is_read() {
    for depth in [0, 4, 200] {
        let graph = answering(Vec::new());
        let record = HeldRecord::default();

        let refused = build_knowledge_graph(
            &id("res-main"),
            depth,
            &graph,
            &record,
            &Weave::of(Signal::Applied),
            &Counted::default(),
        )
        .await
        .expect_err("the depth is out of bounds");

        assert_eq!(refused.to_string(), "depth must be between 1 and 3");
        assert_eq!(graph.given.load(Ordering::SeqCst), 0);
        assert!(record.asked.all().is_empty());
    }
}
