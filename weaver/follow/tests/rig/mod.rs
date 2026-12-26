//! A Weaver for a test: a real one, over a transport a test scripts and a
//! graph in the process.
//!
//! What stands in for the Archivist is `World`: what the record holds, which
//! a test adds to as the Archivist does when something happens. The rig
//! answers the Weaver's reads from it: the catalog and the list of
//! conversations over the bus, and the record by position and a resource's
//! annotations as the Archivist's own surface does. The catalog and the annotations are answered as a view holds
//! them, which here is what a second graph, folded from the same record,
//! holds. A test that delivers an event is a Weaver that was following when
//! it happened, and one that does not is a Weaver whose stream missed it.
//!
//! A test's clock is paused: whoever waits on something that does not come
//! is told so at once.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::FutureExt;
use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use tokio::task::yield_now;
use xynolog::read_as;
use xynolog::testing::faulty_transport::FaultyTransport;
use xynolog::timing::ClientTiming;
use xynolog::transport::{Frame, Transport};
use xynolog::types::{
    Annotation, AnnotationId, BusFrame, ConnectionState, ConversationId, GetAnnotationsResponse,
    KbDid, Motivation, ResourceDescriptor, ResourceId, StoredEventResponse, TurnId, WeaverHealth,
    WeaverHealthReconcileSummary,
};
use xynolog_core::streams::StreamName;
use xynolog_graph::codec::{Codec, CodecError};
use xynolog_graph::store::{
    AddedTurn, EntityTypeCount, GraphConnection, GraphConversation, GraphDatabase, GraphError,
    GraphReader, Reference, ResourceChange, ResourceListing, ResourceQuery,
};
use xynolog_graph_drivers::memory::MemoryGraphDatabase;
use xynolog_service::archivist::{AnnotationReads, AnnotationsUnread};
use xynolog_service::follower::{Cursors, Record, RecordUnread, log_of};
use xynolog_weaver_follow::apply::{Unapplied, apply};
use xynolog_weaver_follow::fold::Refused;
use xynolog_weaver_follow::weaver::{Parts, Weaver, channels};

pub const ADA: &str = "did:web:example.org:users:ada";

/// The operation a Weaver asks the catalog with.
pub const CATALOG: &str = "browse:resources-requested";

/// The operation a Weaver asks the list of conversations with.
pub const CONVERSATIONS: &str = "browse:conversations-requested";

/// How long a scenario waits for what it waits on before it fails.
pub const AT_MOST: Duration = Duration::from_secs(20);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .expect("no test panicked while it held the rig")
}

/// A resource's id, by its name in a scenario.
pub fn id(resource: &str) -> ResourceId {
    ResourceId::new(resource).expect("a scenario's resource names are ids")
}

/// An annotation's id, by its name in a scenario.
pub fn annotation_id(annotation: &str) -> AnnotationId {
    AnnotationId::new(annotation).expect("a scenario's annotation names are ids")
}

/// A conversation's id, by its name in a scenario.
pub fn conversation_id(conversation: &str) -> ConversationId {
    ConversationId::new(conversation).expect("a scenario's conversation names are ids")
}

/// A turn's id, by its name in a scenario.
pub fn turn_id(turn: &str) -> TurnId {
    TurnId::new(turn).expect("a scenario's turn names are ids")
}

/// What `future` comes to, failing where it has not come to it within
/// `AT_MOST`.
pub async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(AT_MOST, future)
        .await
        .expect("it came to pass within the time a scenario is given")
}

/// Wait until `holds`, and fail where it does not hold within `AT_MOST`.
pub async fn until(holds: impl Fn() -> bool) {
    within(async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
}

/// Give the Weaver turns enough to go on with whatever it could: what a
/// scenario does before it says something did not happen.
pub async fn a_while() {
    for _ in 0..200 {
        yield_now().await;
    }
}

// ── Recorded events ────────────────────────────────────────────────────

/// When an event here was recorded, where a scenario does not say.
pub const RECORDED: &str = "2020-03-04T05:06:07.000Z";

/// A recorded event, as the bus carries one: of `resource`, at `sequence` in
/// its log.
pub fn event(kind: &str, resource: &str, sequence: u64, payload: Value) -> Value {
    json!({
        "id": format!("evt-{resource}-{sequence}-{kind}"),
        "type": kind,
        "timestamp": RECORDED,
        "userId": ADA,
        "resourceId": resource,
        "version": 1,
        "payload": payload,
        "metadata": {"sequenceNumber": sequence},
    })
}

/// The same, recorded at `at`.
pub fn at(mut event: Value, at: &str) -> Value {
    event["timestamp"] = json!(at);
    event
}

/// The `yield:created` of a resource with these entity types, at the first
/// place in its log.
pub fn created(resource: &str, entity_types: &[&str]) -> Value {
    let ada = json!({"@type": "Person", "@id": ADA});
    event(
        "yield:created",
        resource,
        1,
        json!({
            "name": format!("Name of {resource}"),
            "format": "text/markdown",
            // As the Archivist writes one: a SHA-256, in lower-case hex, with nothing before it.
            "contentChecksum": "5f".repeat(32),
            "generator": ada,
            "creator": ada,
            "wasAttributedTo": ada,
            "entityTypes": entity_types,
        }),
    )
}

pub fn archived(resource: &str, sequence: u64) -> Value {
    event("mark:archived", resource, sequence, json!({}))
}

pub fn unarchived(resource: &str, sequence: u64) -> Value {
    event("mark:unarchived", resource, sequence, json!({}))
}

pub fn tagged(resource: &str, sequence: u64, entity_type: &str) -> Value {
    event(
        "mark:entity-tag-added",
        resource,
        sequence,
        json!({"entityType": entity_type}),
    )
}

pub fn untagged(resource: &str, sequence: u64, entity_type: &str) -> Value {
    event(
        "mark:entity-tag-removed",
        resource,
        sequence,
        json!({"entityType": entity_type}),
    )
}

/// A body item that is an entity tag.
pub fn tag(value: &str) -> Value {
    json!({"type": "TextualBody", "value": value, "purpose": "tagging"})
}

/// A body item that is a link to a resource.
pub fn link(to: &str) -> Value {
    json!({"type": "SpecificResource", "source": to, "purpose": "linking"})
}

/// The `mark:added` of a reference on a resource, with these body items.
pub fn added(resource: &str, sequence: u64, annotation: &str, body: &[Value]) -> Value {
    let mut reference = json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": annotation,
        "motivation": "linking",
        "target": {
            "source": resource,
            "selector": {"type": "TextQuoteSelector", "exact": "some words"},
        },
        "creator": {"@type": "Person", "@id": ADA},
        "created": RECORDED,
    });
    // An annotation has a body or none: there is no empty list of bodies.
    if !body.is_empty() {
        reference["body"] = json!(body);
    }
    event(
        "mark:added",
        resource,
        sequence,
        json!({"annotation": reference}),
    )
}

/// The same, of an annotation the record states no creator of.
pub fn added_by_nobody(resource: &str, sequence: u64, annotation: &str) -> Value {
    let mut added = added(resource, sequence, annotation, &[]);
    added["payload"]["annotation"]
        .as_object_mut()
        .expect("an annotation is an object")
        .remove("creator");
    added
}

pub fn removed(resource: &str, sequence: u64, annotation: &str) -> Value {
    event(
        "mark:removed",
        resource,
        sequence,
        json!({"annotationId": annotation}),
    )
}

pub fn body_updated(
    resource: &str,
    sequence: u64,
    annotation: &str,
    operations: &[Value],
) -> Value {
    event(
        "mark:body-updated",
        resource,
        sequence,
        json!({"annotationId": annotation, "operations": operations}),
    )
}

/// A recorded event of `conversation`, at `sequence` in its log. It names no
/// resource whose log it is of.
fn in_conversation(kind: &str, conversation: &str, sequence: u64, mut payload: Value) -> Value {
    payload["conversationId"] = json!(conversation);
    let mut event = event(kind, conversation, sequence, payload);
    event
        .as_object_mut()
        .expect("an event is an object")
        .remove("resourceId");
    event
}

/// A resource, and the content it had when it was referred to.
fn at_checksum(resource: &str) -> Value {
    json!({"resourceId": resource, "contentChecksum": "5f".repeat(32)})
}

/// The `yield:turn-added` of a turn whose message is `message`, after the
/// turn `prior` where it names one.
pub fn turn_added(
    conversation: &str,
    sequence: u64,
    turn: &str,
    prior: Option<&str>,
    message: &str,
) -> Value {
    let mut payload = json!({"turnId": turn, "message": at_checksum(message)});
    if let Some(prior) = prior {
        payload["priorTurnId"] = json!(prior);
    }
    in_conversation("yield:turn-added", conversation, sequence, payload)
}

/// The `conversation:run-started` of a run that answers `turn`, whose model
/// was given these texts.
pub fn run_started(conversation: &str, sequence: u64, turn: &str, given: &[&str]) -> Value {
    let given: Vec<Value> = given.iter().map(|text| at_checksum(text)).collect();
    let payload = json!({
        "runId": format!("run-{sequence}"),
        "answersTurnId": turn,
        "shownFromTurnId": turn,
        "given": given,
    });
    in_conversation("conversation:run-started", conversation, sequence, payload)
}

/// The `mark:conversation-named` of a conversation.
pub fn conversation_named(conversation: &str, sequence: u64) -> Value {
    let payload = json!({"name": format!("Name {sequence} of {conversation}")});
    in_conversation("mark:conversation-named", conversation, sequence, payload)
}

fn read(event: &Value) -> StoredEventResponse {
    read_as(event.clone()).unwrap_or_else(|fault| panic!("{event} is no recorded event: {fault}"))
}

// ── The knowledge base ─────────────────────────────────────────────────

/// A read or a write that waits: `began` is told when it begins to wait, and
/// it goes on once `let_go` is told.
#[derive(Clone, Default)]
pub struct Held {
    began: Arc<Notify>,
    let_go: Arc<Notify>,
}

impl Held {
    /// Wait until what is held has begun.
    pub async fn began(&self) {
        within(self.began.notified()).await;
    }

    pub fn let_go(&self) {
        self.let_go.notify_one();
    }

    async fn wait(&self) {
        self.began.notify_one();
        self.let_go.notified().await;
    }
}

/// What the record holds, and what its keeper answers for it.
#[derive(Default)]
struct Kept {
    /// Each log's events, in the order they were recorded.
    record: BTreeMap<StreamName, Vec<StoredEventResponse>>,
    /// The annotations the record states no creator of, by resource. A view
    /// keeps one, and a graph cannot.
    nobodys: BTreeMap<ResourceId, Vec<Annotation>>,
    /// Whether the Archivist's own surface does not answer for the record.
    unread: bool,
    /// The most events one read of a log holds, where a test says.
    a_read_holds: Option<usize>,
    /// The operations the bus answers with a failure, and the failure.
    refusing: BTreeMap<String, Value>,
    /// What the next read of a resource's annotations waits on.
    holding: Option<Held>,
}

/// The knowledge base: the record, its views, and what reads both for the
/// Weaver.
#[derive(Default)]
pub struct World {
    /// What the record's views hold, as far as a graph can.
    pub views: MemoryGraphDatabase,
    kept: Mutex<Kept>,
}

impl World {
    /// Put events in the record, as the Archivist does: kept, and folded into
    /// its views. Nothing is delivered.
    pub async fn recorded(&self, events: &[Value]) {
        for stated in events {
            let event = read(stated);
            let folded = apply(&self.views, &event).await;
            let mut kept = locked(&self.kept);
            match folded {
                Ok(()) => {}
                Err(Unapplied::Refused(Refused::NoCreator(_))) => {
                    let annotation = read_as(stated["payload"]["annotation"].clone())
                        .expect("a scenario's annotations are annotations");
                    let resource = event.resource_id.clone().expect("it is on a resource");
                    kept.nobodys.entry(resource).or_default().push(annotation);
                }
                Err(unfolded) => panic!("the views take every other event: {unfolded}"),
            }
            kept.record
                .entry(log_of(&event).expect("an event of a log"))
                .or_default()
                .push(event);
        }
    }

    /// Put an event in the record that no view is made from.
    pub fn recorded_alone(&self, stated: &Value) {
        let event = read(stated);
        let log = log_of(&event).expect("an event of a log");
        locked(&self.kept)
            .record
            .entry(log)
            .or_default()
            .push(event);
    }

    /// Lose a log, and keep the view of it: one the record cannot account
    /// for.
    pub fn lose_the_log_of(&self, resource: &str) {
        locked(&self.kept).record.remove(&log_of_resource(resource));
    }

    /// Put the record of a resource back to where it was after its first
    /// `events` events. Its views are made again from the record.
    pub async fn rewind(&self, resource: &str, events: usize) {
        let record = {
            let mut kept = locked(&self.kept);
            kept.record
                .get_mut(&log_of_resource(resource))
                .expect("a resource of the record")
                .truncate(events);
            kept.record.clone()
        };
        let cleared = self.views.clear_database().await;
        cleared.expect("the graph in memory is cleared");
        for event in record.values().flatten() {
            let folded = apply(&self.views, event).await;
            folded.expect("the views took it before");
        }
    }

    /// Whether the Archivist's own surface answers for the record.
    pub fn answers_for_the_record(&self, answers: bool) {
        locked(&self.kept).unread = !answers;
    }

    /// Have one read of a log hold at most so many events.
    pub fn a_read_holds(&self, at_most: usize) {
        locked(&self.kept).a_read_holds = Some(at_most);
    }

    /// Every conversation the record holds.
    pub fn conversations(&self) -> Vec<ConversationId> {
        let kept = locked(&self.kept);
        let of = |log: &StreamName| match log {
            StreamName::Conversation(id) => Some(id.clone()),
            StreamName::Resource(_) | StreamName::Vocabulary | StreamName::Principal(_) => None,
        };
        kept.record.keys().filter_map(of).collect()
    }

    /// Have the bus answer every request of `operation` with a failure of
    /// this code.
    pub fn refuse(&self, operation: &str, code: &str) {
        let failure = json!({"code": code, "message": format!("{operation} is refused")});
        locked(&self.kept)
            .refusing
            .insert(operation.to_owned(), failure);
    }

    /// Have the bus answer `operation` again.
    pub fn answer(&self, operation: &str) {
        locked(&self.kept).refusing.remove(operation);
    }

    /// Have the next read of a resource's annotations wait, once it has read
    /// them.
    pub fn hold_the_next_annotations(&self) -> Held {
        let held = Held::default();
        locked(&self.kept).holding = Some(held.clone());
        held
    }

    /// What the Archivist answers a request on the bus with.
    fn answered(&self, operation: &str, payload: &Map<String, Value>) -> Value {
        let number = |name: &str| payload[name].as_u64().expect("a page is of numbers") as usize;
        let (offset, limit) = (number("offset"), number("limit"));
        match operation {
            CATALOG => self.listed(payload, offset, limit),
            CONVERSATIONS => self.conversations_listed(payload, offset, limit),
            other => panic!("the Weaver asks nothing on {other}"),
        }
    }

    /// A page of the list of conversations.
    fn conversations_listed(
        &self,
        payload: &Map<String, Value>,
        offset: usize,
        limit: usize,
    ) -> Value {
        assert_eq!(
            payload.get("conversationIds"),
            None,
            "the Weaver asks for every conversation"
        );
        let held = self.conversations();
        let page: Vec<Value> = held
            .iter()
            .skip(offset)
            .take(limit)
            .map(|id| {
                json!({
                    "conversationId": id.as_str(),
                    "title": format!("Title of {id}"),
                    "began": RECORDED,
                    "lastAddedTo": RECORDED,
                    "writers": [{"@type": "Person", "@id": ADA}],
                })
            })
            .collect();
        json!({"conversations": page, "total": held.len(), "offset": offset, "limit": limit})
    }

    /// A page of the catalog.
    fn listed(&self, payload: &Map<String, Value>, offset: usize, limit: usize) -> Value {
        assert_eq!(
            payload.get("archived"),
            None,
            "the Weaver asks for every resource, the archived among them"
        );
        let page = ResourceQuery {
            offset,
            limit,
            ..every()
        };
        // The views are in the process, and reading them waits on nothing.
        let listing = self
            .views
            .list_resources(&page)
            .now_or_never()
            .expect("a read of a graph in the process is done at once")
            .expect("the views list what they hold");
        json!({
            "resources": listing.resources,
            "total": listing.total,
            "offset": offset,
            "limit": limit,
        })
    }
}

/// The log of the conversation `id`.
pub fn log_of_conversation(id: &str) -> StreamName {
    StreamName::Conversation(conversation_id(id))
}

/// The log of the resource `id`.
pub fn log_of_resource(id: &str) -> StreamName {
    StreamName::Resource(ResourceId::new(id).expect("a resource's id"))
}

impl Record for World {
    async fn logs(&self) -> Result<BTreeMap<StreamName, u64>, RecordUnread> {
        // A real read waits on a request, and so gives up its turn.
        yield_now().await;
        let kept = locked(&self.kept);
        if kept.unread {
            return Err(RecordUnread("the Archivist did not answer".to_owned()));
        }
        Ok(kept
            .record
            .iter()
            .filter_map(|(log, events)| {
                Some((log.clone(), events.last()?.metadata.sequence_number))
            })
            .collect())
    }

    async fn after(
        &self,
        log: &StreamName,
        sequence: u64,
    ) -> Result<Vec<StoredEventResponse>, RecordUnread> {
        yield_now().await;
        let kept = locked(&self.kept);
        if kept.unread {
            return Err(RecordUnread("the Archivist did not answer".to_owned()));
        }
        Ok(kept
            .record
            .get(log)
            .into_iter()
            .flatten()
            .filter(|event| event.metadata.sequence_number > sequence)
            .take(kept.a_read_holds.unwrap_or(usize::MAX))
            .cloned()
            .collect())
    }
}

impl AnnotationReads for World {
    async fn read_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<GetAnnotationsResponse, AnnotationsUnread> {
        let mut annotations = annotations_on(&self.views, resource_id).await;
        let holding = {
            let mut kept = locked(&self.kept);
            let nobodys = kept.nobodys.get(resource_id);
            annotations.extend(nobodys.into_iter().flatten().cloned());
            kept.holding.take()
        };
        if let Some(held) = holding {
            held.wait().await;
        }
        Ok(GetAnnotationsResponse {
            total: annotations.len() as u64,
            annotations,
            motivation: None,
        })
    }
}

// ── The graph ──────────────────────────────────────────────────────────

/// A write of the graph a test has fail, or wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Writes {
    /// A change of whether a resource is archived.
    Archiving,
    /// The storing of a resource.
    Storing,
    /// The removal of a resource.
    Removing,
    /// The clearing of the graph.
    Clearing,
}

/// A graph in the process, which fails the writes a test names, as a
/// database that does not answer.
#[derive(Default)]
pub struct Graph {
    /// What it holds. A test that changes it here changes it behind the
    /// Weaver.
    pub memory: MemoryGraphDatabase,
    failing: Mutex<BTreeSet<Writes>>,
    /// What it holds that reads back as none: a resource itself, or an
    /// annotation on it.
    unreadable: Mutex<BTreeSet<(ResourceId, Option<AnnotationId>)>>,
    /// The conversations it holds that read back as none.
    unreadable_conversations: Mutex<BTreeSet<ConversationId>>,
    holding: Mutex<Option<Held>>,
    answering: Mutex<Option<(Writes, Held)>>,
}

impl Graph {
    /// Fail every such write from now on.
    pub fn fail(&self, write: Writes) {
        locked(&self.failing).insert(write);
    }

    /// Take every write again.
    pub fn recover(&self) {
        locked(&self.failing).clear();
    }

    /// Change a resource of the graph behind the Weaver.
    pub async fn changed(&self, resource: &str, change: ResourceChange) {
        let changed = self.memory.update_resource(&id(resource), &change).await;
        changed.expect("the graph holds the resource");
    }

    /// Hold a resource, or an annotation on it, in a shape that reads back
    /// as none, until it is removed.
    pub fn hold_unreadably(&self, resource: &str, annotation: Option<&str>) {
        locked(&self.unreadable).insert((id(resource), annotation.map(annotation_id)));
    }

    /// Hold a conversation in a shape that reads back as none, until it is
    /// removed.
    pub fn hold_conversation_unreadably(&self, conversation: &str) {
        locked(&self.unreadable_conversations).insert(conversation_id(conversation));
    }

    /// Answer a read, unless `of` is so of something that reads back as
    /// none.
    fn reads(
        &self,
        of: impl Fn(&ResourceId, Option<&AnnotationId>) -> bool,
    ) -> Result<(), GraphError> {
        let unreadable = locked(&self.unreadable);
        let Some((resource, annotation)) = unreadable
            .iter()
            .find(|(resource, annotation)| of(resource, annotation.as_ref()))
        else {
            return Ok(());
        };
        let (codec, id) = match annotation {
            Some(annotation) => (Codec::Annotation, annotation.to_string()),
            None => (Codec::Resource, resource.to_string()),
        };
        Err(GraphError::Codec(CodecError::Malformed {
            codec,
            id,
            said: "its generator is no agent".to_owned(),
        }))
    }

    /// Lose a resource of the graph behind the Weaver.
    pub async fn lost(&self, resource: &str) {
        let lost = self.memory.delete_resource(&id(resource)).await;
        lost.expect("the graph in memory is written");
    }

    /// Have the next removal of a resource wait before it is done.
    pub fn hold_the_next_removal(&self) -> Held {
        let held = Held::default();
        *locked(&self.holding) = Some(held.clone());
        held
    }

    /// Have the next such write be done, and wait before it is answered.
    pub fn hold_the_answer_to(&self, write: Writes) -> Held {
        let held = Held::default();
        *locked(&self.answering) = Some((write, held.clone()));
        held
    }

    /// Answer a write that is done, once a test that holds its answer lets
    /// go.
    async fn answers<T>(&self, write: Writes, done: T) -> T {
        let held = locked(&self.answering)
            .take_if(|(holding, _)| *holding == write)
            .map(|(_, held)| held);
        if let Some(held) = held {
            held.wait().await;
        }
        done
    }

    fn takes(&self, write: Writes) -> Result<(), GraphError> {
        if locked(&self.failing).contains(&write) {
            return Err(GraphError::Unreached(
                "the database did not answer".to_owned(),
            ));
        }
        Ok(())
    }
}

impl GraphReader for Graph {
    async fn connect(&self) -> Result<(), GraphError> {
        self.memory.connect().await
    }

    async fn disconnect(&self) -> Result<(), GraphError> {
        self.memory.disconnect().await
    }

    async fn get_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceDescriptor>, GraphError> {
        // A real read waits on a request, and so gives up its turn.
        yield_now().await;
        self.reads(|resource, annotation| resource == resource_id && annotation.is_none())?;
        self.memory.get_resource(resource_id).await
    }

    async fn list_resources(&self, query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
        self.memory.list_resources(query).await
    }

    async fn get_resource_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<Annotation>, GraphError> {
        yield_now().await;
        self.reads(|resource, annotation| resource == resource_id && annotation.is_some())?;
        self.memory.get_resource_annotations(resource_id).await
    }

    async fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        motivation: Option<Motivation>,
    ) -> Result<Vec<Reference>, GraphError> {
        self.memory
            .get_resource_referenced_by(resource_id, motivation)
            .await
    }

    async fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<GraphConnection>, GraphError> {
        self.memory.get_resource_connections(resource_id).await
    }

    async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
        self.memory.get_entity_type_stats().await
    }
}

impl GraphDatabase for Graph {
    async fn create_resource(
        &self,
        resource: &ResourceDescriptor,
    ) -> Result<ResourceDescriptor, GraphError> {
        self.takes(Writes::Storing)?;
        yield_now().await;
        self.memory.create_resource(resource).await
    }

    async fn update_resource(
        &self,
        resource_id: &ResourceId,
        change: &ResourceChange,
    ) -> Result<ResourceDescriptor, GraphError> {
        let archives = change.archived().is_some();
        if archives {
            self.takes(Writes::Archiving)?;
        }
        yield_now().await;
        let changed = self.memory.update_resource(resource_id, change).await;
        if archives {
            return self.answers(Writes::Archiving, changed).await;
        }
        changed
    }

    async fn delete_resource(&self, resource_id: &ResourceId) -> Result<(), GraphError> {
        self.takes(Writes::Removing)?;
        let holding = locked(&self.holding).take();
        if let Some(held) = holding {
            held.wait().await;
        }
        let removed = self.memory.delete_resource(resource_id).await;
        locked(&self.unreadable).retain(|(resource, _)| resource != resource_id);
        self.answers(Writes::Removing, removed).await
    }

    async fn create_annotation(&self, annotation: &Annotation) -> Result<Annotation, GraphError> {
        yield_now().await;
        self.memory.create_annotation(annotation).await
    }

    async fn get_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, GraphError> {
        yield_now().await;
        self.reads(|_, annotation| annotation == Some(annotation_id))?;
        self.memory.get_annotation(annotation_id).await
    }

    async fn update_annotation(
        &self,
        annotation_id: &AnnotationId,
        updates: &Map<String, Value>,
    ) -> Result<Annotation, GraphError> {
        yield_now().await;
        self.memory.update_annotation(annotation_id, updates).await
    }

    async fn delete_annotation(&self, annotation_id: &AnnotationId) -> Result<(), GraphError> {
        yield_now().await;
        let removed = self.memory.delete_annotation(annotation_id).await;
        locked(&self.unreadable)
            .retain(|(_, annotation)| annotation.as_ref() != Some(annotation_id));
        removed
    }

    async fn store_turn(&self, turn: &AddedTurn) -> Result<(), GraphError> {
        yield_now().await;
        self.memory.store_turn(turn).await
    }

    async fn give_texts(
        &self,
        conversation_id: &ConversationId,
        given: &[ResourceId],
    ) -> Result<(), GraphError> {
        yield_now().await;
        self.memory.give_texts(conversation_id, given).await
    }

    async fn get_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> Result<Option<GraphConversation>, GraphError> {
        yield_now().await;
        if locked(&self.unreadable_conversations).contains(conversation_id) {
            return Err(GraphError::Codec(CodecError::Malformed {
                codec: Codec::Conversation,
                id: conversation_id.to_string(),
                said: "its first turn has no message".to_owned(),
            }));
        }
        self.memory.get_conversation(conversation_id).await
    }

    async fn delete_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> Result<(), GraphError> {
        yield_now().await;
        let removed = self.memory.delete_conversation(conversation_id).await;
        locked(&self.unreadable_conversations).remove(conversation_id);
        removed
    }

    async fn clear_database(&self) -> Result<(), GraphError> {
        self.takes(Writes::Clearing)?;
        let cleared = self.memory.clear_database().await;
        locked(&self.unreadable).clear();
        locked(&self.unreadable_conversations).clear();
        self.answers(Writes::Clearing, cleared).await
    }
}

/// The query that answers every resource.
fn every() -> ResourceQuery {
    ResourceQuery {
        entity_types: Vec::new(),
        search: None,
        archived: None,
        offset: 0,
        limit: usize::MAX,
    }
}

/// Every resource a graph holds, newest first.
pub async fn resources_of(graph: &MemoryGraphDatabase) -> Vec<ResourceDescriptor> {
    let listing = graph.list_resources(&every()).await;
    listing.expect("the graph lists what it holds").resources
}

/// The annotations a graph holds on a resource, newest first.
pub async fn annotations_on(
    graph: &MemoryGraphDatabase,
    resource_id: &ResourceId,
) -> Vec<Annotation> {
    let on_it = graph.get_resource_annotations(resource_id).await;
    on_it.expect("the graph answers what is on a resource")
}

/// What a graph holds of a conversation.
pub async fn conversation_in(
    graph: &MemoryGraphDatabase,
    conversation_id: &ConversationId,
) -> Option<GraphConversation> {
    let held = graph.get_conversation(conversation_id).await;
    held.expect("the graph in memory answers")
}

// ── The rig ────────────────────────────────────────────────────────────

/// What a Weaver goes on with when it is stopped and started again: its
/// knowledge base, its graph, and where its cursors are kept.
pub struct Lasting {
    pub world: Arc<World>,
    pub graph: Arc<Graph>,
    pub cursors: PathBuf,
}

/// A file of the test's own, not made yet, for a Weaver's cursors.
fn no_cursors() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir()
        .join(format!(
            "xynolog-weaver-follow-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
        .join("cursors.json")
}

impl Lasting {
    /// A knowledge base and a graph that hold nothing.
    pub fn new() -> Lasting {
        Lasting {
            world: Arc::default(),
            graph: Arc::default(),
            cursors: no_cursors(),
        }
    }

    /// The same knowledge base and graph, for a Weaver that kept no cursors.
    pub fn with_no_cursors(self) -> Lasting {
        Lasting {
            cursors: no_cursors(),
            ..self
        }
    }
}

/// A Weaver that is following from `begin` to `stop`, and what it is made of.
pub struct Rig {
    pub world: Arc<World>,
    pub graph: Arc<Graph>,
    pub transport: FaultyTransport,
    pub cursors: PathBuf,
    pub weaver: Weaver<Graph, World>,
}

impl Rig {
    /// A Weaver over a knowledge base and a graph that hold nothing, whose
    /// start is done.
    pub async fn start() -> Rig {
        Rig::start_on(Lasting::new()).await
    }

    /// A Weaver over what is given, whose start is done: its first sweep, and
    /// the reconcile after it.
    pub async fn start_on(lasting: Lasting) -> Rig {
        let rig = Rig::begin(lasting);
        within(rig.weaver.reconciled()).await;
        rig.settled().await;
        rig
    }

    /// A Weaver over what is given, that has only begun.
    pub fn begin(lasting: Lasting) -> Rig {
        let Lasting {
            world,
            graph,
            cursors,
        } = lasting;
        let answering = world.clone();
        let transport =
            FaultyTransport::answering(&channels(), Vec::new(), move |operation, payload| {
                Ok(Some(answering.answered(operation, payload)))
            });
        let refusing = world.clone();
        transport.refuse_when(move |operation, _| {
            locked(&refusing.kept).refusing.get(operation).cloned()
        });
        let weaver = Weaver::start(Parts {
            graph: graph.clone(),
            archivist: world.clone(),
            transport: Arc::new(transport.clone()) as Arc<dyn Transport>,
            timing: ClientTiming::default(),
            cursors: Cursors::new(cursors.clone()),
        });
        Rig {
            world,
            graph,
            transport,
            cursors,
            weaver,
        }
    }

    /// Stop the Weaver, and answer what one started after it goes on with.
    pub async fn stop(self) -> Lasting {
        within(self.weaver.close()).await;
        within(self.transport.close()).await;
        Lasting {
            world: self.world,
            graph: self.graph,
            cursors: self.cursors,
        }
    }

    /// Deliver events to the Weaver, as the bus does: each on the channel of
    /// its type.
    pub fn deliver(&self, events: &[Value]) {
        for stated in events {
            let kind = stated["type"].as_str().expect("an event states its type");
            self.carry(kind, stated.clone(), None);
        }
    }

    /// Deliver a frame of these to the Weaver.
    pub fn carry(&self, channel: &str, payload: Value, correlation_id: Option<&str>) {
        let Value::Object(payload) = payload else {
            panic!("a frame's payload is an object")
        };
        let mut bus_frame = BusFrame::new(channel, payload);
        bus_frame.correlation_id = correlation_id.map(str::to_owned);
        self.transport.deliver(Frame {
            bus_frame,
            trace: None,
            stream_id: None,
        });
    }

    /// Events that were recorded while the Weaver was following: recorded,
    /// delivered and applied.
    pub async fn happened(&self, events: &[Value]) {
        self.world.recorded(events).await;
        self.deliver(events);
        self.settled().await;
    }

    /// Command the Weaver to rebuild a resource, or the whole graph where
    /// none is named.
    pub fn rebuild(&self, resource: Option<&str>, correlation_id: &str) {
        let payload = match resource {
            None => json!({}),
            Some(resource) => json!({"resourceId": resource}),
        };
        self.carry("weave:rebuild", payload, Some(correlation_id));
    }

    /// Drop the stream: what is recorded until it opens again is never
    /// delivered.
    pub async fn dropped(&self) {
        self.transport.set_state(ConnectionState::Reconnecting);
        self.settled().await;
    }

    /// Open the stream again after a drop.
    pub fn reopens(&self) {
        self.transport.set_state(ConnectionState::Connecting);
        self.transport.set_state(ConnectionState::Open);
    }

    /// Open the stream again after a drop, and wait until the sweep that
    /// follows has taken what the record holds.
    pub async fn reopened(&self) {
        self.reopens();
        self.settled().await;
    }

    /// Wait until the Weaver has taken every event delivered so far,
    /// signalled what it took, and answered what it was commanded.
    pub async fn settled(&self) {
        within(async {
            for _ in 0..3 {
                // A frame is taken up a turn or two after it is delivered, and the follower is told of a change of the
                // stream's state a turn after it is made.
                for _ in 0..20 {
                    yield_now().await;
                }
                self.weaver.settled().await;
            }
        })
        .await;
    }

    // ── What the Weaver did ────────────────────────────────────────────

    /// Each log's cursor, as the Weaver kept them: the last event of it
    /// taken.
    pub fn applied(&self) -> BTreeMap<StreamName, u64> {
        Cursors::new(self.cursors.clone()).held()
    }

    /// How far each resource's log was taken, as the Weaver signalled it on
    /// `weave:applied`, in the order it did.
    pub fn signalled(&self) -> BTreeMap<String, Vec<u64>> {
        let mut marks: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for frame in self.emitted("weave:applied") {
            let resource = frame.payload["resourceId"].as_str().expect("a resource");
            let sequence = frame.payload["sequenceNumber"].as_u64().expect("a place");
            marks.entry(resource.to_owned()).or_default().push(sequence);
        }
        marks
    }

    /// What the Weaver emitted on a channel, in order.
    pub fn emitted(&self, channel: &str) -> Vec<BusFrame> {
        self.transport
            .emitted()
            .into_iter()
            .map(|frame| frame.bus_frame)
            .filter(|frame| frame.channel == channel)
            .collect()
    }

    /// The rebuilds answered so, by the correlation ids of the commands.
    pub fn answered(&self, channel: &str) -> Vec<String> {
        self.emitted(channel)
            .into_iter()
            .map(|frame| frame.correlation_id.expect("an answer names its command"))
            .collect()
    }

    /// What each rebuild that failed was answered with, in order.
    pub fn failures(&self) -> Vec<String> {
        self.emitted("weave:rebuild-failed")
            .iter()
            .map(|frame| {
                let message = frame.payload["message"].as_str();
                message.expect("a failure says why").to_owned()
            })
            .collect()
    }

    /// How many times the Weaver asked for the catalog.
    pub fn catalogs(&self) -> usize {
        self.emitted(CATALOG).len()
    }

    pub fn health(&self) -> WeaverHealth {
        let kb = KbDid::new("did:web:example.org").expect("a knowledge base's DID");
        self.weaver.health(kb)()
    }

    /// What the reconcile its start ended with found and did.
    pub fn reconciled(&self) -> WeaverHealthReconcileSummary {
        let reconcile = self.health().reconcile;
        let summary = reconcile.summary.clone();
        summary.unwrap_or_else(|| panic!("the reconcile is done: {reconcile:?}"))
    }

    /// The graph's resource of this name.
    pub async fn resource(&self, resource: &str) -> Option<ResourceDescriptor> {
        let held = self.graph.memory.get_resource(&id(resource)).await;
        held.expect("the graph in memory answers")
    }

    /// The annotations the graph holds on a resource, by their names.
    pub async fn annotations(&self, resource: &str) -> Vec<String> {
        annotations_on(&self.graph.memory, &id(resource))
            .await
            .iter()
            .map(|annotation| annotation.id.as_str().to_owned())
            .collect()
    }

    /// What refers to a resource in the graph, by its name: the annotations
    /// that link to it, and the conversations it is a message of or was given
    /// in.
    pub async fn referring_to(&self, resource: &str) -> Vec<String> {
        let referring = self
            .graph
            .memory
            .get_resource_referenced_by(&id(resource), None)
            .await;
        referring
            .expect("the graph in memory answers")
            .iter()
            .map(|reference| match reference {
                Reference::Annotation(annotation) => annotation.id.to_string(),
                Reference::Conversation(conversation_id) => conversation_id.to_string(),
            })
            .collect()
    }

    /// The graph holds what the record's views hold: every resource, every
    /// annotation of each, and every conversation.
    pub async fn same_as_the_views(&self) {
        let of_record = resources_of(&self.world.views).await;
        assert_eq!(resources_of(&self.graph.memory).await, of_record);
        for resource in &of_record {
            assert_eq!(
                annotations_on(&self.graph.memory, &resource.id).await,
                annotations_on(&self.world.views, &resource.id).await,
                "the annotations on {}",
                resource.id
            );
        }
        for conversation_id in self.world.conversations() {
            assert_eq!(
                conversation_in(&self.graph.memory, &conversation_id).await,
                conversation_in(&self.world.views, &conversation_id).await,
                "the conversation {conversation_id}"
            );
        }
    }
}

/// What a reconcile that checked `resources_checked` resources, and no
/// conversation, found and did.
pub fn summary(
    resources_checked: u64,
    divergent: u64,
    healed: u64,
    heal_failures: u64,
    orphaned: u64,
) -> WeaverHealthReconcileSummary {
    WeaverHealthReconcileSummary {
        resources_checked,
        conversations_checked: 0,
        divergent,
        healed,
        heal_failures,
        orphaned,
    }
}
