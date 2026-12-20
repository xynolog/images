//! The Librarian, over a transport a test delivers frames through and
//! doubles of what it reads by.
//!
//! protocol/contract/LIBRARIAN.md § What it answers, § Order, § Limits and
//! § Stopping state the rules. What each request is answered with is its own
//! module's, and has its own tests. Here is what the Librarian adds: each
//! request is answered once, under its correlation id, on its result channel
//! or its failure channel; a signal is noted while a request is in hand;
//! gathers take their turns; a request that fails ends nothing; and a
//! stopped Librarian takes nothing more.
//!
//! The record is the Archivist's, asked over the same transport, and the two
//! folds are the real ones: a wait in a gather is ended by a signal a test
//! delivers.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::task::yield_now;
use tokio::time::Instant;
use xynolog::bus::{OPERATIONS, reply_channels_for};
use xynolog::errors::{BusRequestError, TransportError, TransportErrorCode};
use xynolog::event_bus::EventBus;
use xynolog::protocol_data::librarian_followed;
use xynolog::service_texts::archivist_messages_unsent_not_sent;
use xynolog::testing::faulty_transport::FaultyTransport;
use xynolog::testing::kit::FaultAction;
use xynolog::timing::ClientTiming;
use xynolog::transport::{
    BoxFuture, FailureListener, Failures, Frame, Frames, PendingReply, ResourceHold,
    STREAM_BACKLOG, Transport,
};
use xynolog::types::{
    Annotation, BusFrame, ConnectionState, Envelope, InferenceLimits, ResourceDescriptor,
    ResourceId, SmeltSettledOutcome, TraceCarrier,
};
use xynolog_graph::store::{GraphDatabase, GraphReader, ResourceListing};
use xynolog_graph_drivers::memory::MemoryGraphDatabase;
use xynolog_librarian_answers::librarian::{Librarian, Parts, channels};
use xynolog_librarian_answers::progress::{SmeltProgress, WeaveProgress};
use xynolog_librarian_answers::reads::{SmeltWaits, WeaveWaits};
use xynolog_librarian_answers::record::AWAITED;
use xynolog_logging::testing::{logged_by, logging};
use xynolog_service::content::Content;

use crate::doubles::{
    Anchored, Embedding, Graph, HeldProfiles, Index, Model, Served, described, hit, id, reference,
};
use crate::gathering::SETTLE;
use crate::table::{protocol, wire};

const QUAY: &str = "res-quay";
const FERRY: &str = "res-ferry";
const ROCK: &str = "res-rock";
const NOWHERE: &str = "res-nowhere";
const MAIN: &str = "res-main";

const CROSSING: &str = "ann-crossing";
const LANDING: &str = "ann-landing";
const REFERENCE: &str = "ann-ref";

/// A bound no test waits out.
const LONG: Duration = Duration::from_secs(1000);

/// How long a test waits for what is to come before it fails, by its
/// stopped clock.
const PATIENCE: Duration = Duration::from_secs(2);

/// What a Librarian is handed, where a test states it. The Archivist answers
/// with `held` and `annotations`, and loses a reply as `archivist` says.
struct Given<G> {
    held: Vec<(ResourceDescriptor, u64)>,
    annotations: Vec<(ResourceId, Annotation)>,
    archivist: Vec<FaultAction>,
    graph: G,
    index: Index,
    content: Served,
    matcher: Model,
    gatherer: Model,
    /// The channels no frame is sent on: the bus refuses each.
    refused: &'static [&'static str],
}

impl<G: GraphReader + 'static> Given<G> {
    /// Nothing is held, nothing is found and no model answers.
    fn nothing_but(graph: G) -> Given<G> {
        Given {
            held: Vec::new(),
            annotations: Vec::new(),
            archivist: Vec::new(),
            graph,
            index: Index {
                answer: Some(Ok(Vec::new())),
                annotations: Some(Ok(Vec::new())),
                alike: vec![Ok(Vec::new()); 8],
                stamp: Some(Ok(None)),
                ..Index::default()
            },
            content: Served::default(),
            matcher: Model::of(None),
            gatherer: Model::of(None),
            refused: &[],
        }
    }

    /// Start a Librarian of it, with the clock stopped: it moves only where
    /// nothing is left to do but wait.
    async fn start(self) -> World<G> {
        tokio::time::pause();
        let Given {
            held,
            annotations,
            archivist,
            graph,
            index,
            content,
            matcher,
            gatherer,
            refused,
        } = self;
        let answered = {
            let held = held.clone();
            move |operation: &str, asked: &Map<String, Value>| {
                answer_of(operation, asked, &held, &annotations)
            }
        };
        let transport = FaultyTransport::answering(&channels(), archivist, answered);
        transport.refuse_when(move |operation, asked| {
            let of_none = operation == "browse:resource-requested"
                && !held
                    .iter()
                    .any(|(resource, _)| asked["resourceId"] == resource.id.as_str());
            of_none.then(not_found)
        });
        let (graph, weave, smelt) = (
            Arc::new(graph),
            Arc::new(WeaveProgress::new()),
            Arc::new(SmeltProgress::new()),
        );
        let librarian = Librarian::start(Parts {
            graph: graph.clone(),
            vectors: index,
            embedding: Embedding::of(Some(vec![1.0])),
            matcher,
            gatherer,
            content,
            anchored: Anchored::default(),
            weave: weave.clone(),
            smelt: smelt.clone(),
            transport: Arc::new(Refusing {
                faulty: transport.clone(),
                refused,
            }),
            timing: ClientTiming::default(),
            settle_within: SETTLE,
            semantic_floor: 0.6,
        })
        .await;
        World {
            transport,
            graph,
            weave,
            smelt,
            librarian,
        }
    }
}

fn not_found() -> Value {
    json!({"code": "not-found", "message": "the record holds no such resource"})
}

/// What the Archivist answers of what it holds.
fn answer_of(
    operation: &str,
    asked: &Map<String, Value>,
    held: &[(ResourceDescriptor, u64)],
    annotations: &[(ResourceId, Annotation)],
) -> Result<Option<Value>, String> {
    let of = |resource: &ResourceId| asked["resourceId"] == resource.as_str();
    let described = held.iter().find(|(resource, _)| of(&resource.id));
    let response = match (operation, described) {
        ("browse:resource-requested", Some((resource, last))) => {
            json!({"resource": wire(resource), "lastSequence": last})
        }
        ("browse:annotation-requested", Some((resource, _))) => {
            let (_, annotation) = annotations
                .iter()
                .find(|(on, held)| of(on) && asked["annotationId"] == held.id.as_str())
                .ok_or("the test states no such annotation")?;
            json!({
                "annotation": wire(annotation),
                "resource": wire(resource),
                "resolvedResource": null,
            })
        }
        ("browse:profiles-requested", _) => {
            json!({"profiles": wire(&HeldProfiles::of_ada().held)})
        }
        _ => {
            return Err(format!(
                "the Librarian asked {operation}, which it is not to"
            ));
        }
    };
    Ok(Some(response))
}

/// A Librarian that is taking frames, and what it was handed.
struct World<G> {
    transport: FaultyTransport,
    graph: Arc<G>,
    weave: Arc<WeaveProgress>,
    smelt: Arc<SmeltProgress>,
    librarian: Librarian,
}

fn frame(channel: &str, payload: Value, correlation_id: Option<&str>) -> Frame {
    let Value::Object(payload) = payload else {
        panic!("a frame carries an object");
    };
    Frame {
        bus_frame: BusFrame {
            channel: channel.to_owned(),
            payload,
            correlation_id: correlation_id.map(ToOwned::to_owned),
            scope: None,
        },
        trace: None,
        stream_id: None,
    }
}

impl<G> World<G> {
    /// Deliver a request, as the bus does.
    fn ask(&self, channel: &str, payload: Value, correlation_id: &str) {
        self.transport
            .deliver(frame(channel, payload, Some(correlation_id)));
    }

    /// Deliver a signal, as the bus does.
    fn tell(&self, channel: &str, payload: Value) {
        self.transport.deliver(frame(channel, payload, None));
    }

    /// What the Librarian has emitted on a channel, in order.
    fn emitted(&self, channel: &str) -> Vec<Frame> {
        emitted(&self.transport, channel)
    }

    /// What the Librarian emits on a channel, once there are `count`.
    async fn answered<const COUNT: usize>(&self, channel: &str) -> [Frame; COUNT] {
        let begun = Instant::now();
        loop {
            let frames = self.emitted(channel);
            if frames.len() >= COUNT {
                return frames
                    .try_into()
                    .unwrap_or_else(|more: Vec<Frame>| panic!("{channel} was sent {more:?}"));
            }
            assert!(
                begun.elapsed() < PATIENCE,
                "{} of {COUNT} frames were sent on {channel}, of all sent: {:?}",
                frames.len(),
                self.transport.emitted(),
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    /// The correlation ids of what was emitted on a channel, in order.
    fn answered_for(&self, channel: &str) -> Vec<String> {
        let frames = self.emitted(channel);
        frames.iter().map(correlation_id).collect()
    }

    /// The resources whose description was asked of the Archivist, in order.
    fn described(&self) -> Vec<String> {
        let asked = self.emitted("browse:resource-requested");
        asked
            .iter()
            .map(|frame| frame.bus_frame.payload["resourceId"].to_string())
            .map(|quoted| quoted.trim_matches('"').to_owned())
            .collect()
    }

    /// Answer each description of `resource` that is still awaited: the
    /// record holds none.
    fn no_such(&self, resource: &str) {
        let awaited = self.transport.pending_replies();
        for asked in self.emitted("browse:resource-requested") {
            let correlation_id = correlation_id(&asked);
            if asked.bus_frame.payload["resourceId"] == resource
                && awaited.contains(&correlation_id)
            {
                let reply = frame("browse:resource-failed", not_found(), Some(&correlation_id));
                self.transport.deliver(reply);
            }
        }
    }
}

fn emitted(transport: &FaultyTransport, channel: &str) -> Vec<Frame> {
    let mut frames = transport.emitted();
    frames.retain(|frame| frame.bus_frame.channel == channel);
    frames
}

fn correlation_id(frame: &Frame) -> String {
    frame
        .bus_frame
        .correlation_id
        .clone()
        .expect("a request, and a reply, carries a correlation id")
}

/// Whose request a reply answers, and with what.
fn said(reply: &Frame) -> (String, Value) {
    (
        correlation_id(reply),
        Value::Object(reply.bus_frame.payload.clone()),
    )
}

/// Give up some turns: long enough for whatever could be answered to be, and
/// no time at all.
async fn turns() {
    for _ in 0..200 {
        yield_now().await;
    }
}

/// A picture. It has no text to index, so no gather of it waits for the
/// index.
fn picture(resource: &str) -> ResourceDescriptor {
    let picture = json!({"mediaType": "image/png", "checksum": "sha256:1"});
    described(resource, json!({"representations": [picture]}))
}

async fn weave_in(graph: &MemoryGraphDatabase, resource: &str) {
    graph
        .create_resource(&picture(resource))
        .await
        .expect("the store takes a resource");
}

/// The record and the graph hold the quay, with the crossing on it.
async fn quay() -> Given<MemoryGraphDatabase> {
    let graph = MemoryGraphDatabase::new();
    weave_in(&graph, QUAY).await;
    let crossing = reference(CROSSING, QUAY, json!({}));
    Given {
        held: vec![(picture(QUAY), 1)],
        annotations: vec![(id(QUAY), crossing)],
        ..Given::nothing_but(graph)
    }
}

/// A gather around an annotation, for which no text is read.
fn around(annotation: &str, on: &str) -> Value {
    json!({
        "annotationId": annotation,
        "resourceId": on,
        "options": {"includeSourceContext": false, "includeTargetContext": false},
    })
}

/// A gather around a resource, for which no text is read and no model asked.
fn whole(resource: &str) -> Value {
    json!({
        "resourceId": resource,
        "options": {"depth": 1, "maxResources": 10, "includeContent": false, "includeSummary": false},
    })
}

fn summarizing(annotation: &str, on: &str) -> Value {
    json!({"annotationId": annotation, "resourceId": on})
}

/// A search for what `REFERENCE`, on `MAIN`, could refer to, with no model
/// asked: gathered around the reference, which selects the words `Black
/// Hawk`, or around `MAIN` itself, which no reference search answers.
fn searching(around_a_resource: bool) -> Value {
    let source = wire(&picture(MAIN));
    let focus = if around_a_resource {
        json!({"kind": "resource", "resource": source})
    } else {
        json!({
            "kind": "annotation",
            "annotation": wire(&reference(REFERENCE, MAIN, json!({}))),
            "sourceResource": source,
            "selected": {"text": "Black Hawk"},
        })
    };
    json!({
        "resourceId": MAIN,
        "referenceId": REFERENCE,
        "useSemanticScoring": false,
        "context": {"focus": focus, "graph": {"nodes": [], "edges": []}, "metadata": {}},
    })
}

/// A graph whose listings answer these resources, or fail with `failing`.
fn listing(resources: Vec<ResourceDescriptor>) -> Graph {
    let total = resources.len();
    let listing = ResourceListing { resources, total };
    Graph {
        by_name: Some(Ok(listing.clone())),
        by_entity_type: Some(Ok(listing)),
        ..Graph::default()
    }
}

fn down() -> Graph {
    Graph {
        by_name: Some(Err("the graph is down".to_owned())),
        ..Graph::default()
    }
}

/// The lines of a log with this message, by the test that logged them.
fn lines(test: &str, message: &str) -> Vec<Map<String, Value>> {
    let mut lines = logged_by(&format!("librarian::{test}"));
    lines.retain(|line| line["message"] == message);
    lines
}

/// A `FaultyTransport` that refuses to send a frame on the channels named,
/// and is the `FaultyTransport` in all else.
struct Refusing {
    faulty: FaultyTransport,
    refused: &'static [&'static str],
}

const REFUSED: &str = "the gateway refused the frame";

impl Transport for Refusing {
    fn base_url(&self) -> &str {
        self.faulty.base_url()
    }

    fn emit<'a>(
        &'a self,
        channel: &'a str,
        payload: Map<String, Value>,
        envelope: Envelope,
    ) -> BoxFuture<'a, Result<Option<u64>, TransportError>> {
        if self.refused.contains(&channel) {
            let refused = TransportError::without_response(REFUSED, TransportErrorCode::Error);
            return Box::pin(async { Err(refused) });
        }
        self.faulty.emit(channel, payload, envelope)
    }

    fn frames(&self, channel: &str) -> Result<Frames, BusRequestError> {
        self.faulty.frames(channel)
    }

    fn is_subscribed(&self, channel: &str) -> bool {
        self.faulty.is_subscribed(channel)
    }

    fn subscribe_to_resource(&self, resource_id: &ResourceId) -> ResourceHold {
        self.faulty.subscribe_to_resource(resource_id)
    }

    fn state(&self) -> tokio::sync::watch::Receiver<ConnectionState> {
        self.faulty.state()
    }

    fn failures(&self) -> Failures {
        self.faulty.failures()
    }

    fn tell_failures_to(&self, listener: FailureListener) {
        self.faulty.tell_failures_to(listener);
    }

    fn track_reply(&self, correlation_id: &str, reply_channels: &[&str]) -> PendingReply {
        self.faulty.track_reply(correlation_id, reply_channels)
    }

    fn bridge_into(&self, bus: Arc<EventBus>) {
        self.faulty.bridge_into(bus);
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        self.faulty.close()
    }
}

// What its stream names.

/// Every operation of the Librarian's two actors, the signals Protocol
/// lists, and the replies of what it asks.
#[test]
fn its_stream_names_what_it_answers_what_it_follows_and_the_replies_of_what_it_asks() {
    let followed = librarian_followed(&protocol()).expect("the table is read as its type");
    let mut named: Vec<&str> = OPERATIONS
        .iter()
        .map(|operation| operation.request)
        .filter(|request| request.starts_with("match:") || request.starts_with("gather:"))
        .collect();
    named.extend(followed.signals.iter().map(String::as_str));
    named.extend(reply_channels_for(&AWAITED));
    named.sort_unstable();

    let mut channels = channels();
    channels.sort_unstable();
    assert_eq!(channels, named);
}

// Each request, answered and failed.

#[tokio::test]
async fn a_gather_around_an_annotation_is_answered_with_its_annotation_and_a_failure_names_it_too()
{
    let world = quay().await.start().await;
    world.ask("gather:requested", around(CROSSING, QUAY), "c-1");
    world.ask("gather:requested", around(LANDING, NOWHERE), "c-2");

    let [complete] = world.answered("gather:complete").await;
    let (asked, reply) = said(&complete);
    assert_eq!(asked, "c-1");
    assert_eq!(reply["annotationId"], CROSSING);
    assert_eq!(reply["response"]["focus"]["kind"], "annotation");

    let [failed] = world.answered("gather:failed").await;
    let failure = json!({"annotationId": LANDING, "message": "Source resource not found"});
    assert_eq!(said(&failed), ("c-2".to_owned(), failure));
}

#[tokio::test]
async fn a_gather_around_a_resource_is_answered_with_its_resource_and_a_failure_names_it_too() {
    let world = quay().await.start().await;
    world.ask("gather:resource-requested", whole(QUAY), "c-1");
    world.ask("gather:resource-requested", whole(NOWHERE), "c-2");

    let [complete] = world.answered("gather:resource-complete").await;
    let (asked, reply) = said(&complete);
    assert_eq!(asked, "c-1");
    assert_eq!(reply["resourceId"], QUAY);
    assert_eq!(reply["response"]["focus"]["kind"], "resource");

    let [failed] = world.answered("gather:resource-failed").await;
    let failure = json!({"resourceId": NOWHERE, "message": "Resource not found"});
    assert_eq!(said(&failed), ("c-2".to_owned(), failure));
}

/// The rock was made as the search is asked, so its age is none: the clock a
/// search counts recency by is the one on the wall.
#[tokio::test]
async fn a_reference_search_is_answered_with_its_reference_and_a_failure_names_it_too() {
    let made = jiff::Timestamp::now().to_string();
    let rock = described(ROCK, json!({"name": "Black Hawk", "dateCreated": made}));
    let world = Given::nothing_but(listing(vec![rock])).start().await;
    world.ask("match:search-requested", searching(false), "c-1");
    world.ask("match:search-requested", searching(true), "c-2");

    let [results] = world.answered("match:search-results").await;
    let (asked, reply) = said(&results);
    assert_eq!(asked, "c-1");
    assert_eq!(reply["referenceId"], REFERENCE);
    let found = &reply["response"][0];
    assert_eq!(found["@id"], ROCK);
    assert_eq!(found["wasAttributedTo"]["name"], "Ada Lovelace");
    assert_eq!(found["matchReason"], "exact name match");
    // 25 for its name, and 5 for having been made now.
    assert_eq!(found["score"], 30.0);

    let [failed] = world.answered("match:search-failed").await;
    let failure = json!({
        "referenceId": REFERENCE,
        "message": "Matcher expected annotation focus, received 'resource'",
    });
    assert_eq!(said(&failed), ("c-2".to_owned(), failure));
}

#[tokio::test]
async fn a_text_search_is_answered_with_its_page() {
    let world = Given::nothing_but(listing(Vec::new())).start().await;
    world.ask("match:resources-requested", json!({"search": "   "}), "c-1");

    let [result] = world.answered("match:resources-result").await;
    let page = json!({"response": {
        "resources": [], "total": 0, "offset": 0, "limit": 50, "matchKind": "lexical",
    }});
    assert_eq!(said(&result), ("c-1".to_owned(), page));
}

/// What is found by meaning is kept where it scores the floor or more.
#[tokio::test]
async fn a_text_search_keeps_what_scores_the_floor_its_librarian_was_handed() {
    let graph = MemoryGraphDatabase::new();
    for resource in [ROCK, QUAY] {
        weave_in(&graph, resource).await;
    }
    let mut given = Given::nothing_but(graph);
    given.index.answer = Some(Ok(vec![
        hit(ROCK, 0.6, "a fort"),
        hit(QUAY, 0.59, "a pier"),
    ]));
    let world = given.start().await;
    world.ask(
        "match:resources-requested",
        json!({"search": "a stronghold"}),
        "c-1",
    );

    let [result] = world.answered("match:resources-result").await;
    let (_, page) = said(&result);
    assert_eq!(page["response"]["total"], 1);
    assert_eq!(page["response"]["resources"][0]["@id"], ROCK);
}

#[tokio::test]
async fn a_text_search_that_fails_says_why_and_is_logged() {
    logging();
    let world = Given::nothing_but(down()).start().await;
    world.ask(
        "match:resources-requested",
        json!({"search": "quay"}),
        "c-1",
    );

    let [failed] = world.answered("match:resources-failed").await;
    let (asked, failure) = said(&failed);
    assert_eq!(asked, "c-1");
    assert_eq!(failure.as_object().map(Map::len), Some(1));
    let message = failure["message"].as_str().expect("a failure says why");
    assert!(message.contains("the graph is down"), "{message}");
}

#[test]
fn a_request_that_fails_is_logged_with_its_channel_its_correlation_id_and_why() {
    let logged = lines(
        "a_text_search_that_fails_says_why_and_is_logged",
        "A request failed, and is answered on its failure channel",
    );
    let [line] = &logged[..] else {
        panic!("one request failed: {logged:?}");
    };
    assert_eq!(line["level"], "error");
    assert_eq!(line["channel"], "match:resources-requested");
    assert_eq!(line["correlationId"], "c-1");
    let error = line["error"].as_str().expect("it says why");
    assert!(error.contains("the graph is down"), "{error}");
}

#[tokio::test]
async fn a_summary_is_answered_by_the_gatherers_model_and_fails_with_a_message() {
    let stored = json!({"representations": [
        {"mediaType": "text/plain", "storageUri": "file://quay", "checksum": "sum-of-the-quay"},
    ]});
    let passage = json!({"type": "TextPositionSelector", "start": 2, "end": 7});
    let on = json!({"target": {"source": QUAY, "selector": passage}});
    let mut given = quay().await;
    given.held = vec![(described(QUAY, stored), 1)];
    given.annotations = vec![(id(QUAY), reference(CROSSING, QUAY, on))];
    given.gatherer.texts = vec![Some("The ferry is the only way over.")];
    given.matcher.texts = vec![Some("The Matcher's model is not the one asked.")];
    given.content.held.insert(
        id(QUAY),
        Content {
            data: b"A ferry leaves the quay at dawn.".to_vec(),
            content_type: "text/plain".to_owned(),
        },
    );
    let world = given.start().await;
    world.ask(
        "gather:summary-requested",
        summarizing(CROSSING, QUAY),
        "c-1",
    );
    world.ask(
        "gather:summary-requested",
        summarizing(CROSSING, NOWHERE),
        "c-2",
    );

    let [result] = world.answered("gather:summary-result").await;
    let (asked, reply) = said(&result);
    assert_eq!(asked, "c-1");
    assert_eq!(
        reply["response"]["summary"],
        "The ferry is the only way over."
    );
    assert_eq!(reply["response"]["context"]["selected"], "ferry");

    let [failed] = world.answered("gather:summary-failed").await;
    let failure = json!({"message": "Resource res-nowhere not found in view storage"});
    assert_eq!(said(&failed), ("c-2".to_owned(), failure));
}

/// The requests come as the Librarian has only just begun: it is listening
/// for them by then.
#[tokio::test]
async fn what_refers_to_a_resource_is_answered_with_a_page_and_fails_with_a_message() {
    let world = quay().await.start().await;
    let of = |resource: &str| json!({"resourceId": resource});
    world.ask("gather:referenced-by-requested", of(QUAY), "c-1");
    world.ask("gather:referenced-by-requested", of(NOWHERE), "c-2");

    let [result] = world.answered("gather:referenced-by-result").await;
    let page = json!({"response": {"referencedBy": [], "total": 0, "offset": 0, "limit": 50}});
    assert_eq!(said(&result), ("c-1".to_owned(), page));
    let [failed] = world.answered("gather:referenced-by-failed").await;
    let message = json!({"message": "Resource not found"});
    assert_eq!(said(&failed), ("c-2".to_owned(), message));
}

#[tokio::test]
async fn each_limits_request_is_answered_with_the_limits_of_its_own_actors_engine() {
    let model = |named: &'static str| Model {
        named,
        limits: Some(InferenceLimits::new(200_000, 64_000)),
        ..Model::of(None)
    };
    let world = Given {
        matcher: model("the-matchers"),
        gatherer: model("the-gatherers"),
        ..Given::nothing_but(listing(Vec::new()))
    }
    .start()
    .await;
    world.ask("match:limits-requested", json!({}), "c-1");
    world.ask("gather:limits-requested", json!({}), "c-2");

    for (channel, asked, named) in [
        ("match:limits-result", "c-1", "the-matchers"),
        ("gather:limits-result", "c-2", "the-gatherers"),
    ] {
        let [result] = world.answered(channel).await;
        let limits = json!({"response": {"limits": [{
            "engine": {"provider": "ollama", "model": named},
            "limits": {"contextTokens": 200_000, "maxOutputTokens": 64_000},
        }]}});
        assert_eq!(said(&result), (asked.to_owned(), limits));
    }
}

// A frame that is not its channel's.

#[tokio::test]
async fn a_request_that_is_not_its_channels_is_failed_where_it_states_what_its_failure_names() {
    logging();
    let world = Given::nothing_but(listing(Vec::new())).start().await;
    // It names its annotation, and no resource.
    world.ask("gather:requested", json!({"annotationId": CROSSING}), "c-1");
    // It names no annotation, so there is nothing its failure could name.
    world.ask("gather:requested", json!({"resourceId": 7}), "c-2");
    world.ask("match:resources-requested", json!({}), "c-3");
    // It names its reference, and nothing to search for.
    world.ask(
        "match:search-requested",
        json!({"referenceId": REFERENCE}),
        "c-4",
    );
    // Nobody waits on a request with no correlation id.
    world.tell("gather:summary-requested", json!({}));

    let [gather] = world.answered("gather:failed").await;
    let (asked, failure) = said(&gather);
    assert_eq!(
        (asked.as_str(), &failure["annotationId"]),
        ("c-1", &json!(CROSSING))
    );
    let message = failure["message"].as_str().expect("a failure says why");
    assert!(
        message.starts_with("a frame on gather:requested is not that channel's: "),
        "{message}"
    );

    let [search] = world.answered("match:resources-failed").await;
    let failure = json!({
        "message": "a frame on match:resources-requested is not that channel's: it has no `payload.search`",
    });
    assert_eq!(said(&search), ("c-3".to_owned(), failure));

    let [of_reference] = world.answered("match:search-failed").await;
    let (asked, failure) = said(&of_reference);
    assert_eq!(
        (asked.as_str(), &failure["referenceId"]),
        ("c-4", &json!(REFERENCE))
    );

    turns().await;
    assert_eq!(
        world.transport.emitted().len(),
        3,
        "nothing else is answered"
    );
}

#[test]
fn each_request_that_is_not_its_channels_is_logged_with_its_channel_and_its_fault() {
    let logged = lines(
        "a_request_that_is_not_its_channels_is_failed_where_it_states_what_its_failure_names",
        "A request that is not its channel's was not handled",
    );
    let mut channels: Vec<&str> = logged
        .iter()
        .filter_map(|line| line["channel"].as_str())
        .collect();
    channels.sort_unstable();
    assert_eq!(
        channels,
        [
            "gather:requested",
            "gather:requested",
            "gather:summary-requested",
            "match:resources-requested",
            "match:search-requested",
        ]
    );
    let of_text = logged
        .iter()
        .find(|line| line["channel"] == "match:resources-requested")
        .expect("it is logged");
    assert_eq!(of_text["level"], "error");
    assert_eq!(of_text["fault"], "it has no `payload.search`");
}

#[tokio::test]
async fn a_signal_that_is_not_its_channels_is_passed_by_and_the_next_is_noted() {
    logging();
    let world = Given::nothing_but(listing(Vec::new())).start().await;
    world.tell("weave:applied", json!({"resourceId": QUAY}));
    let smelted = json!({"resourceId": QUAY, "contentChecksum": "sum", "outcome": "smelted"});
    world.tell("smelt:settled", smelted);
    world.tell(
        "weave:applied",
        json!({"resourceId": QUAY, "sequenceNumber": 4}),
    );
    let indexed = json!({"resourceId": QUAY, "contentChecksum": "sum", "outcome": "indexed"});
    world.tell("smelt:settled", indexed);

    let quay = id(QUAY);
    assert_eq!(world.weave.when_applied(&quay, 4, PATIENCE).await, Ok(()));
    assert_eq!(
        world.smelt.when_settled(&quay, "sum", PATIENCE).await,
        Ok(Some(SmeltSettledOutcome::Indexed))
    );
}

#[test]
fn each_signal_that_is_not_its_channels_is_logged_with_its_channel_and_its_fault() {
    let logged = lines(
        "a_signal_that_is_not_its_channels_is_passed_by_and_the_next_is_noted",
        "A signal that is not its channel's was passed by",
    );
    let [applied, settled] = &logged[..] else {
        panic!("two signals were passed by: {logged:?}");
    };
    assert_eq!(applied["level"], "error");
    assert_eq!(applied["channel"], "weave:applied");
    assert_eq!(applied["fault"], "it has no `payload.sequenceNumber`");
    assert_eq!(settled["level"], "error");
    assert_eq!(settled["channel"], "smelt:settled");
}

// Signals, beside what is in hand.

/// The record holds the quay and the graph does not yet, so the gather waits
/// for the Weaver. The signal is what ends the wait: the bound is half a
/// second, and the gather is answered long before it.
#[tokio::test]
async fn a_signal_is_noted_while_the_gather_that_waits_for_it_is_in_hand() {
    let world = Given {
        held: vec![(picture(QUAY), 3)],
        ..Given::nothing_but(MemoryGraphDatabase::new())
    }
    .start()
    .await;
    world.ask("gather:resource-requested", whole(QUAY), "c-1");
    turns().await;
    // Once for the gather itself, and once for how far the graph has to come.
    assert_eq!(world.described(), [QUAY, QUAY]);

    weave_in(&world.graph, QUAY).await;
    world.tell(
        "weave:applied",
        json!({"resourceId": QUAY, "sequenceNumber": 3}),
    );
    turns().await;
    assert_eq!(world.answered_for("gather:resource-complete"), ["c-1"]);
}

/// The index holds nothing of the quay's bytes, so the gather waits for the
/// Smelter, for as long as it was told to.
#[tokio::test]
async fn a_gather_that_waits_for_the_index_is_let_go_by_the_smelters_decision() {
    let mut given = quay().await;
    given.held = vec![(described(QUAY, json!({})), 1)];
    given.index.alike = vec![Ok(Vec::new()), Ok(Vec::new())];
    let world = given.start().await;
    world.ask("gather:resource-requested", whole(QUAY), "c-1");
    turns().await;
    assert_eq!(world.answered_for("gather:resource-complete"), [""; 0]);

    let settled = json!({"resourceId": QUAY, "contentChecksum": "sha256:1", "outcome": "indexed"});
    world.tell("smelt:settled", settled);
    turns().await;
    assert_eq!(world.answered_for("gather:resource-complete"), ["c-1"]);
}

// The order it works in.

/// The Archivist answers a read only when the test has it answer.
fn unanswering<G: GraphReader + 'static>(graph: G) -> Given<G> {
    Given {
        archivist: vec![FaultAction::DropReply],
        ..Given::nothing_but(graph)
    }
}

#[tokio::test]
async fn gathers_of_one_kind_for_one_resource_take_turns_and_no_other_gather_waits_on_them() {
    let world = unanswering(Graph::default()).start().await;
    world.ask("gather:requested", around(CROSSING, QUAY), "c-1");
    world.ask("gather:requested", around(LANDING, QUAY), "c-2");
    world.ask("gather:requested", around(CROSSING, FERRY), "c-3");
    world.ask("gather:resource-requested", whole(QUAY), "c-4");
    world.ask("gather:resource-requested", whole(QUAY), "c-5");
    turns().await;

    // The first gather around an annotation of the quay is in hand, and the second has not begun. The first gather
    // around the quay itself is in hand beside it, the second has not begun, and the one for the ferry is in hand.
    let mut described = world.described();
    described.sort_unstable();
    assert_eq!(described, [FERRY, QUAY, QUAY]);

    world.no_such(FERRY);
    turns().await;
    assert_eq!(world.answered_for("gather:failed"), ["c-3"]);

    world.no_such(QUAY);
    turns().await;
    assert_eq!(world.answered_for("gather:failed"), ["c-3", "c-1"]);
    assert_eq!(world.answered_for("gather:resource-failed"), ["c-4"]);
    assert_eq!(world.described().len(), 5, "each second gather has begun");

    world.no_such(QUAY);
    turns().await;
    assert_eq!(world.answered_for("gather:failed"), ["c-3", "c-1", "c-2"]);
    assert_eq!(world.answered_for("gather:resource-failed"), ["c-4", "c-5"]);
}

#[tokio::test]
async fn a_search_and_a_summary_are_answered_while_a_gather_is_in_hand() {
    let world = unanswering(listing(Vec::new())).start().await;
    world.ask("gather:requested", around(CROSSING, QUAY), "c-1");
    world.ask(
        "gather:summary-requested",
        summarizing(CROSSING, QUAY),
        "c-2",
    );
    world.ask("match:resources-requested", json!({"search": " "}), "c-3");
    world.ask("match:search-requested", searching(false), "c-4");
    world.ask(
        "gather:summary-requested",
        summarizing(CROSSING, FERRY),
        "c-5",
    );
    turns().await;
    assert_eq!(world.answered_for("match:resources-result"), ["c-3"]);
    assert_eq!(world.answered_for("match:search-results"), ["c-4"]);

    world.no_such(FERRY);
    turns().await;
    assert_eq!(world.answered_for("gather:summary-failed"), ["c-5"]);
    assert_eq!(world.answered_for("gather:failed"), [""; 0]);
}

#[tokio::test]
async fn a_request_that_fails_ends_nothing_and_the_next_of_its_lane_is_handled() {
    let mut given = quay().await;
    given.index.alike = vec![
        Err(crate::doubles::IndexFailure::CollectionAbsent),
        Ok(Vec::new()),
    ];
    let world = given.start().await;
    world.ask("gather:resource-requested", whole(QUAY), "c-1");
    world.ask("gather:resource-requested", whole(QUAY), "c-2");

    let [failed] = world.answered("gather:resource-failed").await;
    assert_eq!(correlation_id(&failed), "c-1");
    let [complete] = world.answered("gather:resource-complete").await;
    assert_eq!(correlation_id(&complete), "c-2");
}

// What cannot be sent.

#[tokio::test]
async fn an_answer_that_cannot_be_sent_is_said_on_the_failure_channel_and_the_next_is_handled() {
    logging();
    let world = Given {
        refused: &["gather:complete"],
        ..quay().await
    }
    .start()
    .await;
    world.ask("gather:requested", around(CROSSING, QUAY), "c-1");
    let [failed] = world.answered("gather:failed").await;
    let (asked, failure) = said(&failed);
    assert_eq!(
        (asked.as_str(), &failure["annotationId"]),
        ("c-1", &json!(CROSSING))
    );
    let refused = TransportError::without_response(REFUSED, TransportErrorCode::Error);
    assert_eq!(
        failure["message"],
        archivist_messages_unsent_not_sent(&refused.to_string())
    );

    world.ask("gather:resource-requested", whole(QUAY), "c-2");
    let [complete] = world.answered("gather:resource-complete").await;
    assert_eq!(correlation_id(&complete), "c-2");
}

#[tokio::test]
async fn a_failure_that_cannot_be_sent_is_not_answered_again_and_the_next_is_handled() {
    logging();
    let world = Given {
        refused: &["gather:failed"],
        ..quay().await
    }
    .start()
    .await;
    world.ask("gather:requested", around(LANDING, NOWHERE), "c-1");
    world.ask("gather:requested", around(CROSSING, QUAY), "c-2");
    let [complete] = world.answered("gather:complete").await;
    assert_eq!(correlation_id(&complete), "c-2");
}

#[tokio::test]
async fn neither_an_answer_nor_the_failure_that_says_so_can_be_sent() {
    logging();
    let world = Given {
        refused: &["gather:complete", "gather:failed"],
        ..quay().await
    }
    .start()
    .await;
    world.ask("gather:requested", around(CROSSING, QUAY), "c-1");
    world.ask("gather:resource-requested", whole(QUAY), "c-2");
    let [complete] = world.answered("gather:resource-complete").await;
    assert_eq!(correlation_id(&complete), "c-2");
    turns().await;
}

#[test]
fn what_cannot_be_sent_is_logged_with_its_channel_its_correlation_id_and_why() {
    for (test, unsaid) in [
        (
            "an_answer_that_cannot_be_sent_is_said_on_the_failure_channel_and_the_next_is_handled",
            0,
        ),
        (
            "a_failure_that_cannot_be_sent_is_not_answered_again_and_the_next_is_handled",
            0,
        ),
        (
            "neither_an_answer_nor_the_failure_that_says_so_can_be_sent",
            1,
        ),
    ] {
        let logged = lines(test, "A reply could not be sent");
        let [line] = &logged[..] else {
            panic!("{test}: one reply is not sent: {logged:?}");
        };
        assert_eq!(line["level"], "error", "{test}");
        assert_eq!(line["channel"], "gather:requested", "{test}");
        assert_eq!(line["correlationId"], "c-1", "{test}");
        let error = line["error"].as_str().expect("it says why");
        assert!(error.contains(REFUSED), "{test}: {error}");
        let nor = lines(test, "Nor was the failure that says so");
        assert_eq!(nor.len(), unsaid, "{test}");
    }
}

// The trace a request is of.

#[tokio::test]
async fn a_request_is_answered_in_the_trace_it_was_sent_under_and_so_is_an_answer_that_is_not_sent()
{
    let world = Given {
        refused: &["gather:complete"],
        ..quay().await
    }
    .start()
    .await;
    let trace = TraceCarrier {
        traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
        tracestate: None,
    };
    for (channel, payload) in [
        ("gather:resource-requested", whole(QUAY)),
        ("gather:requested", around(CROSSING, QUAY)),
    ] {
        world.transport.deliver(Frame {
            trace: Some(trace.clone()),
            ..frame(channel, payload, Some("c-1"))
        });
    }
    let [complete] = world.answered("gather:resource-complete").await;
    assert_eq!(complete.trace.as_ref(), Some(&trace));
    let [failed] = world.answered("gather:failed").await;
    assert_eq!(failed.trace.as_ref(), Some(&trace));
}

// Falling behind.

/// More frames come at once than its stream keeps: what was lost is not
/// known, and what comes next is taken.
#[tokio::test]
async fn a_librarian_that_fell_behind_its_stream_says_so_and_goes_on() {
    logging();
    let world = quay().await.start().await;
    for sequence in 0..=STREAM_BACKLOG {
        let applied = json!({"resourceId": QUAY, "sequenceNumber": sequence});
        world.tell("weave:applied", applied);
    }
    world.ask("gather:resource-requested", whole(QUAY), "c-1");
    let [complete] = world.answered("gather:resource-complete").await;
    assert_eq!(correlation_id(&complete), "c-1");
}

#[test]
fn what_a_librarian_lost_is_logged_as_a_warning() {
    let logged = lines(
        "a_librarian_that_fell_behind_its_stream_says_so_and_goes_on",
        "The Librarian fell behind its stream and frames were lost: a request among them is not answered, and a wait for a signal among them runs to its bound",
    );
    let [line] = &logged[..] else {
        panic!("it fell behind once: {logged:?}");
    };
    assert_eq!(line["level"], "warn");
}

// Stopping.

#[tokio::test]
async fn a_stopped_librarian_gives_up_what_is_in_hand_takes_nothing_more_and_lets_go_of_every_wait()
{
    let World {
        transport,
        graph,
        weave,
        smelt,
        librarian,
    } = unanswering(listing(Vec::new())).start().await;
    let deliver = |channel: &str, payload: Value| {
        transport.deliver(frame(channel, payload, Some("c-1")));
    };
    deliver("gather:requested", around(CROSSING, QUAY));
    deliver("gather:summary-requested", summarizing(CROSSING, QUAY));
    let ferry = id(FERRY);
    let waiting = async {
        tokio::join!(
            weave.when_applied(&ferry, 9, LONG),
            smelt.when_settled(&ferry, "sum", LONG)
        )
    };
    let closing = async {
        turns().await;
        librarian.close().await;
    };
    let waited = tokio::time::timeout(PATIENCE, async { tokio::join!(waiting, closing).0 }).await;
    assert_eq!(waited, Ok((Ok(()), Ok(None))), "each wait is let go");
    assert_eq!(emitted(&transport, "browse:resource-requested").len(), 2);
    assert_eq!(transport.emitted().len(), 2, "what was in hand is given up");
    assert!(transport.pending_replies().is_empty(), "and awaits nothing");

    deliver("gather:requested", around(CROSSING, FERRY));
    deliver("match:resources-requested", json!({"search": "quay"}));
    deliver("match:limits-requested", json!({}));
    turns().await;
    assert_eq!(transport.emitted().len(), 2, "nothing more is taken");
    assert!(graph.listed.all().is_empty());
}
