//! The Weaver: what follows the record, applies it to the graph, and repairs
//! what the graph lost.
//!
//! protocol/contract/WEAVER.md states what it does, rule by rule. From
//! `start` to `close` it follows the record by the rule every follower of it
//! keeps (`xynolog_service::follower`): each resource's log and each
//! conversation's, a log with no cursor taken from its first event, each
//! event applied by `crate::apply`. It signals on `weave:applied` how far
//! each run took a resource's log, and nothing of a conversation's, which no
//! reader waits on. Once its first sweep is done it runs reconcile, once:
//! each resource of the catalog, and then each conversation, is compared with
//! the graph (`crate::reconcile`), and a divergent one is rebuilt from the
//! record. Its other piece of work is asked of it: a rebuild, which it
//! answers when it is commanded on `weave:rebuild`.
//!
//! It reaches what it is handed (`Parts`): the graph, through
//! `xynolog-graph`'s store; the record by position and a resource's
//! annotations, from the Archivist's own surface; and everything else, the
//! catalog and the list of conversations among it, through the transport. It
//! opens no file of the record and knows no address.
//!
//! Whatever touches one resource of the graph, or one conversation, is done
//! in its log's lane: a run of its events, the comparison reconcile makes of
//! it, and its rebuild. So none is done in the middle of another.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use xynolog::bus::{Bus, HandlerError, heard, reply_channels_for};
use xynolog::channels::{
    BrowseConversationsRequested, BrowseResourcesRequested, Channel, Empty, PERSISTED_EVENT_TYPES,
    WeaveApplied as Applied, WeaveRebuild,
};
use xynolog::event_bus::EventBus;
use xynolog::timing::ClientTiming;
use xynolog::transport::{Frame, Transport};
use xynolog::types::{
    CommandError, ConversationId, Envelope, FrameRefusal, KbDid, ResourceDescriptor, ResourceId,
    StoredEventResponse, WeaveApplied, WeaverHealth, WeaverHealthReconcile,
    WeaverHealthReconcilePhase, WeaverHealthReconcileSummary,
};
use xynolog_core::streams::StreamName;
use xynolog_graph::codec::CodecError;
use xynolog_graph::store::{GraphDatabase, GraphError};
use xynolog_service::archivist::AnnotationReads;
use xynolog_service::catalog;
use xynolog_service::follower::{
    self, Cursors, Failure, Follower, Projection, Record, Retaken, Unfinished, WithNoCursor,
};

use crate::apply::{Unapplied, apply};
use crate::folded::FOLLOWS;
use crate::reconcile::{Divergence, Logged, of_annotations, of_conversation, of_resource};
use crate::said;

/// What a Weaver is handed. The graph is connected, and the transport's
/// stream names what a Weaver reads (`channels`), before it starts. Nothing
/// it is handed is closed by it: each is whoever made it's to close.
pub struct Parts<G, A> {
    pub graph: Arc<G>,
    /// What reads the record by position, and a resource's annotations.
    pub archivist: Arc<A>,
    pub transport: Arc<dyn Transport>,
    /// How long a request it makes on the bus waits.
    pub timing: ClientTiming,
    pub cursors: Cursors,
}

/// The channels a Weaver reads frames of: every event of the record, and the
/// rebuild it is commanded.
fn read_frames_of() -> Vec<&'static str> {
    let mut named: Vec<&'static str> = PERSISTED_EVENT_TYPES.to_vec();
    named.push(WeaveRebuild::NAME);
    named
}

/// The channels a Weaver's stream names: those it reads frames of, and the
/// replies to what it asks on the bus, the catalog and the list of
/// conversations.
pub fn channels() -> Vec<&'static str> {
    let mut named = read_frames_of();
    named.extend(reply_channels_for(&[
        BrowseResourcesRequested::NAME,
        BrowseConversationsRequested::NAME,
    ]));
    named
}

/// What a log the Weaver follows is of.
#[derive(Clone)]
enum Subject {
    Resource(ResourceId),
    Conversation(ConversationId),
}

impl Subject {
    /// What `log` is of; `None` for one the Weaver does not follow, of which
    /// the graph holds nothing.
    fn of(log: &StreamName) -> Option<Subject> {
        match log {
            StreamName::Resource(id) => Some(Subject::Resource(id.clone())),
            StreamName::Conversation(id) => Some(Subject::Conversation(id.clone())),
            StreamName::Vocabulary | StreamName::Principal(_) => None,
        }
    }

    fn log(&self) -> StreamName {
        match self {
            Subject::Resource(id) => StreamName::Resource(id.clone()),
            Subject::Conversation(id) => StreamName::Conversation(id.clone()),
        }
    }

    fn id(&self) -> &str {
        match self {
            Subject::Resource(id) => id,
            Subject::Conversation(id) => id,
        }
    }

    /// The fields of a line of the log that is about it: its id, beside what
    /// else the line says.
    fn fields(&self, mut beside: Value) -> Value {
        let member = match self {
            Subject::Resource(_) => "resourceId",
            Subject::Conversation(_) => "conversationId",
        };
        beside[member] = json!(self.id());
        beside
    }
}

/// Why something failed, as a line of the log says it.
fn words_of(failure: &Failure) -> String {
    xynolog_logging::chain(&**failure)
}

/// What waits its turn, handed on in the order it was put, and how much of
/// it is not done yet.
struct Queue<T> {
    waiting: mpsc::UnboundedSender<T>,
    undone: watch::Sender<usize>,
}

impl<T> Queue<T> {
    fn new() -> (Arc<Queue<T>>, mpsc::UnboundedReceiver<T>) {
        let (waiting, turns) = mpsc::unbounded_channel();
        let undone = watch::Sender::new(0);
        (Arc::new(Queue { waiting, undone }), turns)
    }

    fn put(&self, one: T) {
        self.undone.send_modify(|undone| *undone += 1);
        // Its reader lives until the Weaver is closed, and nothing put after that is done.
        let _ = self.waiting.send(one);
    }

    fn done(&self) {
        self.undone.send_modify(|undone| *undone -= 1);
    }

    /// Wait until everything put so far is done.
    async fn emptied(&self) {
        // The sender lives as long as the queue does.
        let _ = self
            .undone
            .subscribe()
            .wait_for(|undone| *undone == 0)
            .await;
    }
}

/// What the follower takes each run of a log with: the graph, and the
/// signals of how far each resource's log was taken.
struct Applying<G> {
    graph: Arc<G>,
    signals: Arc<Queue<WeaveApplied>>,
}

impl<G> Applying<G> {
    /// Signal that the graph holds its resource's log up to `event`. An
    /// event of a conversation's names no resource, and is not signalled.
    fn reached(&self, event: &StoredEventResponse) {
        if let Some(resource_id) = event.resource_id.clone() {
            self.signals.put(WeaveApplied {
                resource_id,
                sequence_number: event.metadata.sequence_number,
            });
        }
    }
}

/// An event that was not applied, and why, as a line of the log states them.
fn unapplied(event: &StoredEventResponse, why: &Unapplied) -> Value {
    let said = json!({
        "type": event.r#type,
        "sequenceNumber": event.metadata.sequence_number,
        "error": xynolog_logging::chain(why),
    });
    match follower::log_of(event).ok().as_ref().and_then(Subject::of) {
        Some(subject) => subject.fields(said),
        None => said,
    }
}

impl<G: GraphDatabase + 'static> Projection for Applying<G> {
    /// Apply a run of one log's events to the graph, in order, signal how
    /// far it got, and answer how many it refused as recorded. Any other
    /// failure stops the run where it is: what was applied before it stays
    /// applied, and the log's later events wait for the next sweep.
    async fn take(&self, run: &[StoredEventResponse]) -> Result<u64, Unfinished> {
        let mut refused = 0;
        for (taken, event) in run.iter().enumerate() {
            match apply(&*self.graph, event).await {
                Ok(()) => {}
                Err(refusal @ Unapplied::Refused(_)) => {
                    refused += 1;
                    xynolog_logging::error(
                        "An event the graph cannot take as recorded was taken as nothing",
                        unapplied(event, &refusal),
                    );
                }
                Err(failure @ (Unapplied::Unread(_) | Unapplied::Graph(_))) => {
                    xynolog_logging::error(
                        "Failed to apply event to graph",
                        unapplied(event, &failure),
                    );
                    if let Some(last) = run[..taken].last() {
                        self.reached(last);
                    }
                    return Err(Unfinished {
                        taken,
                        refused,
                        cause: Box::new(failure),
                    });
                }
            }
        }
        if let Some(last) = run.last() {
            self.reached(last);
        }
        Ok(refused)
    }

    /// The graph loses a resource and the annotations on it, or a
    /// conversation and its turns, before its log is taken again from its
    /// first event.
    async fn forget(&self, log: &StreamName) -> Result<(), Failure> {
        match Subject::of(log) {
            Some(Subject::Resource(id)) => Ok(self.graph.delete_resource(&id).await?),
            Some(Subject::Conversation(id)) => Ok(self.graph.delete_conversation(&id).await?),
            None => Ok(()),
        }
    }
}

/// What a Weaver's tasks work with.
struct Working<G: GraphDatabase + 'static, A: Record> {
    graph: Arc<G>,
    archivist: Arc<A>,
    bus: Bus,
    /// Cancelled as the Weaver stops: a page of a list nobody answers is
    /// asked for no more.
    stopping: CancellationToken,
    following: Follower<A, Applying<G>>,
    signals: Arc<Queue<WeaveApplied>>,
    reconcile: watch::Sender<WeaverHealthReconcile>,
}

/// A frame, or the refusal of one, as the stream carried it.
type Carried = Result<Frame, FrameRefusal>;

/// A Weaver, following from `start` until `close`.
pub struct Weaver<G: GraphDatabase + 'static, A: Record> {
    working: Arc<Working<G, A>>,
    commands: Arc<Queue<Carried>>,
    doing: Vec<JoinHandle<()>>,
}

impl<G: GraphDatabase + 'static, A: Record + AnnotationReads> Weaver<G, A> {
    /// Start a Weaver of `parts`: every frame its transport delivers from now
    /// on is handed to it, in the order of delivery, and it starts following
    /// once its stream first opens.
    pub fn start(parts: Parts<G, A>) -> Weaver<G, A> {
        let Parts {
            graph,
            archivist,
            transport,
            timing,
            cursors,
        } = parts;
        let (signals, mut to_signal) = Queue::new();
        let (commands, mut to_answer) = Queue::new();
        let applying = Arc::new(Applying {
            graph: graph.clone(),
            signals: signals.clone(),
        });
        let working = Arc::new(Working {
            graph,
            archivist: archivist.clone(),
            bus: Bus::new(transport.clone(), timing),
            stopping: CancellationToken::new(),
            following: Follower::new(
                archivist,
                applying,
                BTreeSet::from(FOLLOWS),
                WithNoCursor::FromTheFirst,
                cursors,
            ),
            signals,
            reconcile: watch::Sender::new(WeaverHealthReconcile::new(
                WeaverHealthReconcilePhase::Pending,
            )),
        });

        // Every frame the transport delivers from here on is handed over as it is delivered, whatever its
        // channel: one stream, in the order of delivery.
        let delivered = Arc::new(EventBus::new());
        let mut frames = delivered.frames_among(&read_frames_of());
        transport.bridge_into(delivered.clone());

        let (hearing, commanding) = (working.clone(), commands.clone());
        let heard = tokio::spawn(async move {
            // The bus frames are relayed into lives as long as its reader does.
            let _relayed = delivered;
            while let Some(carried) = frames.next().await {
                match carried {
                    Ok(carried) if channel_of(&carried) == WeaveRebuild::NAME => {
                        commanding.put(carried);
                    }
                    Ok(carried) => hearing.delivered(carried),
                    Err(lagged) => {
                        // Frames were let go of before they were read: the events among them are taken by a
                        // sweep. The stream did not drop, so no drop is counted.
                        xynolog_logging::warn(
                            "The Weaver fell behind its stream and frames were lost: the record is swept again, and a rebuild commanded among them is not answered",
                            json!({"error": lagged.to_string()}),
                        );
                        hearing.following.reopened();
                    }
                }
            }
        });

        let (answering, answered) = (working.clone(), commands.clone());
        let rebuilds = tokio::spawn(async move {
            // Each is answered in turn: a rebuild is never done beside another.
            while let Some(carried) = to_answer.recv().await {
                answering.answer_rebuild(carried).await;
                answered.done();
            }
        });

        let signalling = working.clone();
        let signalled = tokio::spawn(async move {
            while let Some(applied) = to_signal.recv().await {
                signalling.signal(&applied).await;
                signalling.signals.done();
            }
        });

        let watching = working.clone();
        let states = transport.state();
        let followed = tokio::spawn(async move {
            watching.following.watch(states).await;
        });

        let reconciling = working.clone();
        let reconciled = tokio::spawn(async move {
            // Once the first sweep has brought the graph in step with the record: what the graph lost that no
            // event will touch again.
            reconciling.following.swept().await;
            reconciling.reconcile_once().await;
        });

        Weaver {
            working,
            commands,
            doing: vec![heard, rebuilds, signalled, followed, reconciled],
        }
    }

    /// Stop: what it follows and what its lanes are doing ends, and its
    /// cursors are written. A reconcile or a rebuild under way ends with
    /// them.
    pub async fn close(self) {
        self.working.stopping.cancel();
        for task in &self.doing {
            task.abort();
        }
        for task in self.doing {
            // Given up on purpose: its end says nothing.
            let _ = task.await;
        }
        self.working.following.aclose().await;
    }

    /// Its health, as the endpoint answers it, asked afresh each time it is
    /// called, for as long as whoever asks holds it: of the knowledge base
    /// `kb`. Nothing is asked of anything else to answer it.
    pub fn health(&self, kb: KbDid) -> impl Fn() -> WeaverHealth + Send + Sync + 'static {
        let working = self.working.clone();
        move || {
            WeaverHealth::new(
                kb.clone(),
                working.following.said(),
                working.reconcile.borrow().clone(),
            )
        }
    }

    /// Wait until the reconcile its first sweep is followed by is done, or
    /// has failed. What a test waits on.
    pub async fn reconciled(&self) {
        // The sender lives as long as the Weaver does.
        let _ = self
            .working
            .reconcile
            .subscribe()
            .wait_for(|reconcile| {
                matches!(
                    reconcile.phase,
                    WeaverHealthReconcilePhase::Done | WeaverHealthReconcilePhase::Failed
                )
            })
            .await;
    }

    /// Wait until every command it was delivered is answered, every event it
    /// was handed taken, and every taking signalled. What a test waits on: a
    /// Weaver that is following is never done.
    pub async fn settled(&self) {
        self.commands.emptied().await;
        self.working.following.settled().await;
        self.working.signals.emptied().await;
    }
}

/// The channel of what the stream carried.
fn channel_of(carried: &Carried) -> &str {
    match carried {
        Ok(frame) => &frame.bus_frame.channel,
        Err(refusal) => &refusal.channel,
    }
}

impl<G: GraphDatabase + 'static, A: Record + AnnotationReads> Working<G, A> {
    // ── Following ──────────────────────────────────────────────────────

    /// A frame of a channel of the record is a hint for the follower. One
    /// that carries no recorded event is passed by: which log it was of
    /// cannot be said, and the next sweep reads the record for it.
    fn delivered(&self, carried: Carried) {
        match carried {
            Ok(frame) => match follower::recorded(&frame) {
                None => {}
                Some(Ok(event)) => self.following.delivered(event),
                Some(Err(fault)) => {
                    said::frame_unrecorded(&frame.bus_frame.channel, &fault).write();
                }
            },
            Err(refusal) => {
                said::frame_unrecorded(&refusal.channel, &refusal.to_string()).write();
            }
        }
    }

    /// Say on the bus how far a resource's log was taken. A signal that is
    /// not sent is not sent again: whoever waits on it waits out its own
    /// deadline, and reads the graph then.
    async fn signal(&self, applied: &WeaveApplied) {
        if let Err(unsent) = self.bus.emit::<Applied>(applied, Envelope::default()).await {
            xynolog_logging::warn(
                "weave:applied emit failed",
                json!({
                    "resourceId": applied.resource_id.as_str(),
                    "sequenceNumber": applied.sequence_number,
                    "error": xynolog_logging::chain(&unsent),
                }),
            );
        }
    }

    // ── Reconcile ──────────────────────────────────────────────────────

    /// Run reconcile, and keep how far it got for the health to answer. One
    /// that fails ends nothing: the Weaver goes on following the record.
    async fn reconcile_once(self: &Arc<Self>) {
        self.reconcile.send_replace(WeaverHealthReconcile::new(
            WeaverHealthReconcilePhase::Running,
        ));
        let came = match self.reconcile().await {
            Ok(summary) => WeaverHealthReconcile {
                summary: Some(summary),
                ..WeaverHealthReconcile::new(WeaverHealthReconcilePhase::Done)
            },
            Err(failure) => {
                let error = words_of(&failure);
                xynolog_logging::error(
                    "Reconcile failed: continuing with a graph that may be behind",
                    json!({"error": error}),
                );
                WeaverHealthReconcile {
                    error: Some(error),
                    ..WeaverHealthReconcile::new(WeaverHealthReconcilePhase::Failed)
                }
            }
        };
        self.reconcile.send_replace(came);
    }

    /// Find and heal a graph that no longer holds what was applied to it
    /// (protocol/contract/WEAVER.md § Reconcile).
    async fn reconcile(self: &Arc<Self>) -> Result<WeaverHealthReconcileSummary, Failure> {
        let resources = catalog::resources(&self.bus, &self.stopping, None).await?;
        let conversations = catalog::conversations(&self.bus, &self.stopping).await?;
        let mut summary = WeaverHealthReconcileSummary {
            resources_checked: resources.len() as u64,
            conversations_checked: conversations.len() as u64,
            divergent: 0,
            healed: 0,
            heal_failures: 0,
            orphaned: 0,
        };
        for resource in resources {
            let subject = Subject::Resource(resource.id.clone());
            let comparing = self.clone();
            let compared = async move { comparing.divergence_of(&resource).await };
            self.compare(&subject, compared, &mut summary).await?;
        }
        for conversation_id in conversations {
            let subject = Subject::Conversation(conversation_id.clone());
            let comparing = self.clone();
            let compared =
                async move { comparing.divergence_of_conversation(conversation_id).await };
            self.compare(&subject, compared, &mut summary).await?;
        }
        let found = json!(summary);
        if summary.divergent > 0 {
            xynolog_logging::warn("Reconcile found divergence", found);
        } else {
            xynolog_logging::info(
                "Reconcile complete: the graph holds what the record says",
                found,
            );
        }
        Ok(summary)
    }

    /// Make one comparison in its log's lane, heal what it finds divergent,
    /// and count both.
    async fn compare(
        &self,
        subject: &Subject,
        compared: impl Future<Output = Result<Option<Divergence>, Failure>> + Send + 'static,
        summary: &mut WeaverHealthReconcileSummary,
    ) -> Result<(), Failure> {
        let Some(divergence) = self.following.in_turn(&subject.log(), compared).await?? else {
            return Ok(());
        };
        summary.divergent += 1;
        let line = said::divergent(subject.id(), divergence);
        line.write();
        let rebuilt = self.rebuild_one(subject).await?;
        if rebuilt.stopped {
            summary.heal_failures += 1;
        } else if rebuilt.taken == 0 {
            // It is listed and the record holds no event of it: there is nothing to rebuild it from. Counted as
            // healed, it would be found and "healed" again at every start.
            summary.orphaned += 1;
            xynolog_logging::warn(
                "Reconcile found an orphaned view: the record holds no events for it, so healing wrote nothing",
                Value::Object(line.fields),
            );
        } else {
            summary.healed += 1;
        }
        Ok(())
    }

    /// How the graph differs from the record in what it holds of a resource
    /// of the catalog. Its annotations are read where nothing of the
    /// resource itself differs. What reads back as no resource, or as no
    /// annotation, is not what the graph is to hold of the record's, and the
    /// rebuild that heals it reads none of it.
    async fn divergence_of(
        &self,
        listed: &ResourceDescriptor,
    ) -> Result<Option<Divergence>, Failure> {
        let unreadable = |error: CodecError| {
            xynolog_logging::warn(
                "What the graph holds of a resource cannot be read",
                json!({"resourceId": listed.id.as_str(), "error": error.to_string()}),
            );
        };
        let held = match self.graph.get_resource(&listed.id).await {
            Err(GraphError::Codec(error)) => {
                unreadable(error);
                None
            }
            held => held?,
        };
        if let Some(divergence) = of_resource(listed, held.as_ref()) {
            return Ok(Some(divergence));
        }
        let recorded = self.archivist.read_annotations(&listed.id).await?;
        let held = match self.graph.get_resource_annotations(&listed.id).await {
            Err(GraphError::Codec(error)) => {
                unreadable(error);
                return Ok(Some(Divergence::AnnotationContentMismatch));
            }
            held => held?,
        };
        Ok(of_annotations(&recorded.annotations, &held)?)
    }

    /// How the graph differs from a conversation's log in what it holds of
    /// the conversation. One that reads back as none has a turn the log does
    /// not, and the rebuild that heals it reads none of it.
    async fn divergence_of_conversation(
        &self,
        conversation_id: ConversationId,
    ) -> Result<Option<Divergence>, Failure> {
        let held = match self.graph.get_conversation(&conversation_id).await {
            Err(GraphError::Codec(error)) => {
                xynolog_logging::warn(
                    "What the graph holds of a conversation cannot be read",
                    json!({"conversationId": conversation_id.as_str(), "error": error.to_string()}),
                );
                return Ok(Some(Divergence::ConversationTurnsMismatch));
            }
            held => held?,
        };
        let logged = self
            .logged(StreamName::Conversation(conversation_id))
            .await?;
        Ok(of_conversation(&logged, held.as_ref()))
    }

    /// What a conversation's log has the graph hold, read to its end. An
    /// event the fold cannot read stops the log wherever it is taken, so the
    /// graph is held to what comes before it.
    async fn logged(&self, log: StreamName) -> Result<Logged, Failure> {
        let mut logged = Logged::default();
        let mut taken = 0;
        loop {
            let events = self.archivist.after(&log, taken).await?;
            let Some(last) = events.last() else {
                return Ok(logged);
            };
            taken = last.metadata.sequence_number;
            for event in &events {
                if logged.take(event).is_err() {
                    return Ok(logged);
                }
            }
        }
    }

    // ── Rebuild ────────────────────────────────────────────────────────

    /// Rebuild one resource, or one conversation, from the record, in its
    /// log's lane (protocol/contract/WEAVER.md § Rebuild).
    async fn rebuild_one(&self, subject: &Subject) -> Result<Retaken, Failure> {
        let named = subject.fields(json!({}));
        xynolog_logging::info("Rebuilding from the record", named.clone());
        let rebuilt = self.following.again(&subject.log()).await?;
        if rebuilt.stopped {
            xynolog_logging::error(
                "Rebuild stopped at an event it could not apply: what the graph holds of it is incomplete",
                named,
            );
        }
        Ok(rebuilt)
    }

    /// Rebuild the whole graph from the record: cleared with no lane
    /// working, and every log followed taken again from its first event.
    async fn rebuild_all(&self) -> Result<Retaken, Failure> {
        xynolog_logging::info("Rebuilding the whole graph from the record", Value::Null);
        let cleared = async { Ok(self.graph.clear_database().await?) };
        let rebuilt = self.following.again_all(cleared).await?;
        if rebuilt.stopped {
            xynolog_logging::error(
                "Rebuild stopped at events it could not apply: the graph is incomplete",
                Value::Null,
            );
        }
        Ok(rebuilt)
    }

    /// Answer one `weave:rebuild`. One whose payload is not its channel's is
    /// passed by: nothing is rebuilt, and nothing is answered.
    async fn answer_rebuild(&self, carried: Carried) {
        let asked = match heard::<WeaveRebuild>(carried)
            .expect("only what came on weave:rebuild waits to be answered")
        {
            Ok(asked) => asked,
            Err(refusal) => {
                said::rebuild_malformed(&refusal).write();
                return;
            }
        };
        let answered = self
            .bus
            .answer::<WeaveRebuild, _>(Ok(asked), |request| {
                self.rebuild(request.payload.resource_id)
            })
            .await;
        if let Err(unsent) = answered {
            xynolog_logging::error(
                "The rebuild could not be answered",
                json!({"error": xynolog_logging::chain(&unsent)}),
            );
        }
    }

    /// Rebuild the resource named, or the whole graph where none is. One
    /// that stopped is a failure: it never answers for a graph it did not
    /// build.
    async fn rebuild(&self, resource_id: Option<ResourceId>) -> Result<Empty, HandlerError> {
        let rebuilt = match &resource_id {
            Some(resource_id) => {
                self.rebuild_one(&Subject::Resource(resource_id.clone()))
                    .await
            }
            None => self.rebuild_all().await,
        };
        match rebuilt {
            Ok(Retaken { stopped: false, .. }) => Ok(Empty {}),
            Ok(Retaken { stopped: true, .. }) => Err(HandlerError::Command(CommandError::new(
                "the rebuild stopped at an event it could not apply: the graph is incomplete; see the Weaver's log",
            ))),
            Err(failure) => {
                xynolog_logging::error(
                    "Rebuild command failed",
                    json!({
                        "resourceId": resource_id.as_ref().map(ResourceId::as_str),
                        "error": words_of(&failure),
                    }),
                );
                Err(HandlerError::Other(failure))
            }
        }
    }
}
