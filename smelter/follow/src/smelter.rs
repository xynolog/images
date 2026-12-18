//! The Smelter: what follows the record, keeps the vector index and the
//! anchored-text store in step with it, and repairs what either lost.
//!
//! protocol/contract/SMELTER.md states what it does, rule by rule. It follows
//! the record from `start` to `close`, by the rule every follower of the
//! record keeps (`xynolog_service::follower`): it starts once its stream
//! first opens, and sweeps the record each time the stream opens after a
//! drop. A resource the record holds and no cursor names at its start is
//! started by a reconcile. Its other piece of work is asked of it: a rebuild
//! of anchored text, which it answers when it is commanded on
//! `smelt:rebuild-anchors`.
//!
//! It reaches what it is handed (`Parts`): the index and the embedding
//! provider (`xynolog_vectors`), the Archivist's surface for a resource's
//! bytes, its annotations and the record by position
//! (`xynolog_service::archivist`), the file its cursors are kept in, the
//! anchored-text store (`crate::anchored`), and everything else through the
//! transport. It knows no address.
//!
//! **The order it works in.** A resource's events are taken one run at a
//! time, in the order of the record, in a lane of the resource's own, and the
//! lanes work beside each other. Within a run, the `mark:added` events that
//! follow one another have one turn, so that the texts they quote are
//! embedded in one batch, and every other event has a turn of its own.
//! Nothing waits for more of them to arrive. The work a start plans, and a
//! rebuild's, takes its turn in the same lanes.
//!
//! **As many PDFs at a time as it is told.** A PDF's text is read or derived,
//! and the PDF is indexed or its anchored text derived, in a PDF turn, of
//! which there are as many as the Smelter's document states (`pdfsAtOnce`),
//! whatever asked for it: an event, a start's planned work or a rebuild. A
//! PDF waiting for a turn holds nothing of itself: whether a resource is a
//! PDF is asked of its description, and its bytes are read when its turn
//! comes. Everything else is done beside them.
//!
//! **What a start plans is looked at again where the record has moved.** A
//! reconcile plans from what it read, and does the work afterwards. A piece
//! of that work whose resource an event has arrived for since is not done as
//! it was planned: it asks the record again, and does what the record wants
//! now. One the record no longer wants is not done, and a line of the log
//! says so.
//!
//! **One resource is declined in one place.** `concluded::conclude` is the
//! only way a resource that was to be indexed is not, and it does what every
//! such decision owes: a line of the log, always; and for a decline, the
//! points taken out and the decision signalled. Nothing outside that module
//! can make a `Concluded`.
//!
//! **A checksum is the SHA-256 of the bytes read, in lower-case hex**, as the
//! Archivist writes the checksum of a representation. The points carry it,
//! an anchored-text entry is filed under it, and `smelt:settled` states it.

mod concluded;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, Weak};

use futures::FutureExt;
use futures::future::join_all;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use xynolog::bus::{Bus, HandlerError, heard};
use xynolog::channels::{self, Channel, Empty, PERSISTED_EVENT_TYPES, SmeltRebuildAnchors};
use xynolog::event_bus::EventBus;
use xynolog::media_types::{TextSource, text_source_of, yields_geometry_of};
use xynolog::resources::{decode_representation, primary_representation, resource_entity_types};
use xynolog::timing::ClientTiming;
use xynolog::transport::{Frame, Transport};
use xynolog::types::{
    Annotation, AnnotationAddedPayload, AnnotationBodyUpdatedPayload, AnnotationId,
    AnnotationRemovedPayload, CommandError, ConnectionState, Envelope, ExtractionDeclinedReason,
    ExtractionMethod, ExtractionOutcome, FollowerFollowing, KbDid, ResourceDescriptor, ResourceId,
    SmeltRebuildAnchorsCommand, SmeltSettled, SmeltSettledOutcome, SmeltSettledReason,
    SmelterHealth, SmelterHealthIndex, SmelterHealthReconcile, SmelterHealthReconcilePhase,
    SmelterReconcileSummary, StoredEventResponse,
};
use xynolog::{Held, read_as};
use xynolog_observability::telemetry::resident_bytes;
use xynolog_service::archivist::AnnotationReads;
use xynolog_service::content::{Content, ContentReads, ContentUnread};
use xynolog_service::follower::{
    self, Cursors, Failure, Followed, Follower, OwnStart, Projection, Record, Unfinished,
    WithNoCursor,
};
use xynolog_smelter_extraction::extraction::PdfExtractor;
use xynolog_smelter_extraction::ocr_engine::OcrEngine;
use xynolog_smelter_extraction::pdf_reader::PdfReader;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::{
    AnnotationPayload, AnnotationStamp, EmbeddingChunk, VectorReader, VectorStore,
};

use crate::anchored::AnchoredTexts;
use crate::applied::Applied;
use crate::chunking::{Chunking, chunk_text};
use crate::failed::Failed;
use crate::reconcile::{Held as HeldNow, Work, classify_embeddable, plan_reconcile, quotes_text};
use crate::record::{Reads, read_replies};
use crate::said;
use concluded::Concluded;

/// How many pieces of planned work are under way at once: a start that finds
/// an empty index must not ask everything of the provider at once
/// (protocol/contract/SMELTER.md § Reconcile, "at most eight items at a
/// time"). The PDFs among them take PDF turns, as many at once as the Smelter
/// is told, and the rest of a wave goes on beside them.
pub const WAVE: usize = 8;

/// What a Smelter is made of, by kind: the index, the embedding provider, the
/// Archivist's surface, the anchored-text store, and the reader and engine a
/// PDF's text is derived with. The binary names the drivers its
/// configuration asks for; a test names its own.
pub trait Kit: Send + Sync + 'static {
    type Index: VectorStore + 'static;
    type Provider: EmbeddingProvider + 'static;
    type Archivist: ContentReads + AnnotationReads + Record + 'static;
    type Anchored: AnchoredTexts + 'static;
    type Reader: PdfReader + 'static;
    type Engine: OcrEngine + 'static;
}

/// What a Smelter is handed. The index is connected, and the transport's
/// stream names what a Smelter reads (`channels`), before it starts. Nothing
/// it is handed is closed by it: each is whoever made it's to close.
pub struct Parts<K: Kit> {
    pub index: Arc<K::Index>,
    /// Shared with whatever else asks it: the index asks it how wide a vector
    /// is when the index is made.
    pub provider: Arc<K::Provider>,
    pub archivist: Arc<K::Archivist>,
    pub anchored: K::Anchored,
    pub extractor: PdfExtractor<K::Reader, K::Engine>,
    pub transport: Arc<dyn Transport>,
    /// How long a request it makes on the bus waits.
    pub timing: ClientTiming,
    pub cursors: Cursors,
    pub chunking: Chunking,
    /// How many PDFs it works on at once.
    pub pdfs_at_once: usize,
}

/// The channels a Smelter reads frames of: every event of the record, and
/// the rebuild it is commanded.
fn read_frames_of() -> Vec<&'static str> {
    let mut named: Vec<&'static str> = PERSISTED_EVENT_TYPES.to_vec();
    named.push(SmeltRebuildAnchors::NAME);
    named
}

/// The channels a Smelter's stream names: those it reads frames of, and the
/// replies to what it asks of the record, which the bus routes to the request
/// that awaits each.
pub fn channels() -> Vec<&'static str> {
    let mut named = read_frames_of();
    named.extend(read_replies());
    named
}

/// The checksum of some bytes, as the Archivist writes one: their SHA-256, in
/// lower-case hex. The one place a checksum is worked out.
fn checksum_of(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether a resource's description says its bytes are a PDF's: whether it
/// is indexed in a PDF turn.
fn a_pdf(described: &ResourceDescriptor) -> bool {
    primary_representation(described).is_some_and(|representation| {
        text_source_of(&representation.media_type) == TextSource::PdfTextLayer
    })
}

/// A recorded event's own payload, read as its type's.
fn own<E: Held + DeserializeOwned>(event: &StoredEventResponse) -> Result<E, String> {
    read_as(Value::Object(event.payload.clone()))
}

/// The reason a decline of a PDF's extraction is signalled with: the same
/// word, in the type `smelt:settled` carries.
fn settled_reason(declined: ExtractionDeclinedReason) -> SmeltSettledReason {
    match declined {
        ExtractionDeclinedReason::NoTextLayer => SmeltSettledReason::NoTextLayer,
        ExtractionDeclinedReason::Encrypted => SmeltSettledReason::Encrypted,
        ExtractionDeclinedReason::Corrupt => SmeltSettledReason::Corrupt,
        ExtractionDeclinedReason::TooLarge => SmeltSettledReason::TooLarge,
    }
}

/// What reading a resource's bytes came to.
enum Read {
    /// Its text, the checksum of the bytes it came from, what those bytes
    /// were read as, and whether it was read from pixels.
    Text {
        text: String,
        checksum: String,
        content_type: String,
        machine_read: bool,
    },
    /// Bytes that were read and give no text to index, and why.
    Declined(Declined),
    /// Bytes that could not be read. Nothing is known of them, so nothing is
    /// decided.
    Unread(ContentUnread),
    /// A PDF's bytes, read outside a PDF turn: the description said they were
    /// not, and they were replaced since.
    OutsideTurn,
}

/// Bytes that were read and give no text to index, and why.
struct Declined {
    checksum: String,
    content_type: String,
    reason: SmeltSettledReason,
}

/// What a resource that was to be indexed and was not came to.
enum Unindexed {
    Declined(Declined),
    Unread(ContentUnread),
}

/// What taking one turn of a run came to: how many of its events were
/// applied, and how many refused as recorded. An event of a kind the Smelter
/// does nothing with is neither: it is taken as nothing.
struct Took {
    applied: u64,
    refused: u64,
}

/// A run's events by turn, in order: the `mark:added` events that follow one
/// another have one, and every other event one of its own.
fn turns(run: &[StoredEventResponse]) -> Vec<&[StoredEventResponse]> {
    run.chunk_by(|one, next| {
        one.r#type == channels::MarkAdded::NAME && next.r#type == channels::MarkAdded::NAME
    })
    .collect()
}

/// One piece of planned work: what it is about, and what it does. Its lane is
/// what it is about: a resource, or an annotation whose point names no
/// resource.
enum Piece {
    Index(ResourceId),
    Restamp(ResourceId),
    Reanchor(ResourceId),
    Purge(ResourceId),
    IndexAnnotations(ResourceId, Vec<Annotation>),
    RestampAnnotations(ResourceId, Vec<AnnotationId>),
    /// The resource its point says it is on, where it names one.
    Unindex(Option<ResourceId>, AnnotationId),
}

impl Piece {
    /// Its kind, as the plan's table words it.
    fn kind(&self) -> &'static str {
        match self {
            Piece::Index(_) => "embed",
            Piece::Restamp(_) => "restamp",
            Piece::Reanchor(_) => "reanchor",
            Piece::Purge(_) => "purge",
            Piece::IndexAnnotations(..) => "embed-annotation",
            Piece::RestampAnnotations(..) => "restamp-annotation",
            Piece::Unindex(..) => "purge-annotation",
        }
    }

    /// The lane it takes its turn in.
    fn lane(&self) -> String {
        match self {
            Piece::Index(resource)
            | Piece::Restamp(resource)
            | Piece::Reanchor(resource)
            | Piece::Purge(resource)
            | Piece::IndexAnnotations(resource, _)
            | Piece::RestampAnnotations(resource, _)
            | Piece::Unindex(Some(resource), _) => resource.as_str().to_owned(),
            // A point that names no resource is no resource's to order it against: the annotation's own id
            // names its lane.
            Piece::Unindex(None, annotation) => annotation.as_str().to_owned(),
        }
    }
}

/// What a piece of planned work came to.
enum Came {
    Done,
    /// A resource it set out to index that was not.
    Concluded(Concluded),
    /// At its turn, the record no longer wanted it: it was not done.
    Unwanted,
    Failed,
}

/// How far a start's reconcile has got, and what it came to, beside the
/// count of events applied and the resources an event has been taken of since
/// the reconcile under way began to read (`None` while none is under way).
struct State {
    events_processed: u64,
    reconcile: SmelterHealthReconcile,
    moved: Option<BTreeSet<ResourceId>>,
}

struct Inner<K: Kit> {
    index: Arc<K::Index>,
    provider: Arc<K::Provider>,
    archivist: Arc<K::Archivist>,
    anchored: K::Anchored,
    extractor: PdfExtractor<K::Reader, K::Engine>,
    reads: Reads<K::Archivist>,
    chunking: Chunking,
    following: Follower<K::Archivist, Projector<K>>,
    /// One held by each PDF that is worked on: from reading its bytes until
    /// its points or its anchored text are written.
    pdf_turns: Semaphore,
    /// Held by a reconcile from its first read to its summary: one asked for
    /// while another runs waits for it.
    reconciling: tokio::sync::Mutex<()>,
    /// Held while planned work is done: a reconcile's and a rebuild's are
    /// never done at once.
    draining: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

/// What the follower takes each run of a resource's log with: the Smelter,
/// as long as there is one.
struct Projector<K: Kit> {
    smelter: Weak<Inner<K>>,
}

impl<K: Kit> Projection for Projector<K> {
    async fn take(&self, run: &[StoredEventResponse]) -> Result<u64, Unfinished> {
        let Some(smelter) = self.smelter.upgrade() else {
            return Err(Unfinished {
                taken: 0,
                refused: 0,
                cause: Box::new(Failed::Stopping),
            });
        };
        smelter.take(run).await
    }

    async fn forget(&self, log: &str) -> Result<(), Failure> {
        let smelter = self
            .smelter
            .upgrade()
            .ok_or_else(|| Box::new(Failed::Stopping) as Failure)?;
        smelter
            .forget(log)
            .await
            .map_err(|failed| Box::new(failed) as Failure)
    }
}

/// A Smelter, following from `start` until `close`.
pub struct Smelter<K: Kit> {
    inner: Arc<Inner<K>>,
    transport: Arc<dyn Transport>,
    stopping: CancellationToken,
    /// How many rebuild commands are delivered and not yet answered.
    commanded: Arc<watch::Sender<usize>>,
    doing: Vec<JoinHandle<()>>,
}

impl<K: Kit> Smelter<K> {
    /// Start a Smelter of `parts`: every frame its transport delivers from
    /// now on is handed to it, in the order of delivery, and it starts
    /// following once its stream first opens.
    pub fn start(parts: Parts<K>) -> Smelter<K> {
        let Parts {
            index,
            provider,
            archivist,
            anchored,
            extractor,
            transport,
            timing,
            cursors,
            chunking,
            pdfs_at_once,
        } = parts;
        let stopping = CancellationToken::new();
        let bus = Bus::new(transport.clone(), timing);
        let reads = Reads::new(bus, archivist.clone(), stopping.clone());
        let inner = Arc::new_cyclic(|smelter: &Weak<Inner<K>>| {
            let starting = smelter.clone();
            let own_start: OwnStart = Box::new(move |logs: BTreeSet<String>| {
                let starting = starting.clone();
                async move {
                    let smelter = starting
                        .upgrade()
                        .ok_or_else(|| Box::new(Failed::Stopping) as Failure)?;
                    xynolog_logging::info(
                        "Starting by a reconcile the resources the record holds and no cursor names",
                        json!({"resources": logs.len()}),
                    );
                    // A reconcile that fails is a failure, and the follower starts them again.
                    smelter
                        .reconcile()
                        .await
                        .map(drop)
                        .map_err(|failed| Box::new(failed) as Failure)
                }
                .boxed()
            });
            let projector = Arc::new(Projector {
                smelter: smelter.clone(),
            });
            Inner {
                index,
                provider,
                archivist: archivist.clone(),
                anchored,
                extractor,
                reads,
                chunking,
                // The logs a Smelter follows: every resource's. The knowledge base's own holds nothing the
                // index is made of.
                following: Follower::new(
                    archivist,
                    projector,
                    BTreeSet::from([Followed::Resources]),
                    WithNoCursor::OwnStart(own_start),
                    cursors,
                ),
                pdf_turns: Semaphore::new(pdfs_at_once),
                reconciling: tokio::sync::Mutex::new(()),
                draining: tokio::sync::Mutex::new(()),
                state: Mutex::new(State {
                    events_processed: 0,
                    reconcile: SmelterHealthReconcile::new(SmelterHealthReconcilePhase::Pending),
                    moved: None,
                }),
            }
        });

        // Every frame the transport delivers from here on is handed over as it is delivered, whatever its
        // channel: one stream, in the order of delivery.
        let delivered = Arc::new(EventBus::new());
        let mut frames = delivered.frames_among(&read_frames_of());
        transport.bridge_into(delivered.clone());
        let commanded = Arc::new(watch::channel(0_usize).0);
        let (command, mut commands) = mpsc::unbounded_channel();
        let mut doing = Vec::new();

        let hearing = inner.clone();
        let counting = commanded.clone();
        doing.push(tokio::spawn(async move {
            // The bus frames are relayed into lives as long as its reader does.
            let _relayed = delivered;
            while let Some(carried) = frames.next().await {
                match carried {
                    Ok(carried) => {
                        let channel = match &carried {
                            Ok(frame) => frame.bus_frame.channel.as_str(),
                            Err(refusal) => refusal.channel.as_str(),
                        };
                        if channel == SmeltRebuildAnchors::NAME {
                            counting.send_modify(|waiting| *waiting += 1);
                            // The receiver lives as long as the Smelter's tasks do.
                            let _ = command.send(carried);
                        } else {
                            match carried {
                                Ok(frame) => hearing.delivered(&frame),
                                Err(refusal) => Inner::<K>::unrecorded(&refusal.channel, &refusal.to_string()),
                            }
                        }
                    }
                    Err(lagged) => {
                        // Frames were let go of before they were read: the events among them are taken by a
                        // sweep. The stream did not drop, so no drop is counted. A rebuild command among them
                        // is not answered.
                        xynolog_logging::warn(
                            "The Smelter fell behind its stream and frames were lost: the record is swept again, and a rebuild commanded among them is not answered",
                            json!({"error": format!("{lagged:?}")}),
                        );
                        hearing.following.reopened();
                    }
                }
            }
        }));

        let answering = inner.clone();
        let answered = commanded.clone();
        doing.push(tokio::spawn(async move {
            // Each is answered in turn: a rebuild is never done beside another.
            while let Some(carried) = commands.recv().await {
                answering.answer_rebuild(carried).await;
                answered.send_modify(|waiting| *waiting -= 1);
            }
        }));

        let watching = inner.clone();
        let states = transport.state();
        doing.push(tokio::spawn(async move {
            // It starts following once its stream first opens, and sweeps the record each time the stream
            // opens after a drop.
            watching.following.watch(states).await;
        }));

        Smelter {
            inner,
            transport,
            stopping,
            commanded,
            doing,
        }
    }

    /// Stop: what it follows and what its lanes are doing ends, and its
    /// cursors are written. A reconcile under way is ended with them.
    pub async fn close(self) {
        self.stopping.cancel();
        for task in &self.doing {
            task.abort();
        }
        for task in self.doing {
            // Given up on purpose: its end says nothing.
            let _ = task.await;
        }
        self.inner.following.aclose().await;
    }

    /// How many events of the record it has applied since it started: of the
    /// kinds it does something with, and not refused. Planned work is not
    /// counted.
    pub fn events_processed(&self) -> u64 {
        self.inner.state().events_processed
    }

    /// How it follows the record, as its health answers it.
    pub fn following(&self) -> FollowerFollowing {
        self.inner.following.said()
    }

    /// How far the latest reconcile has got: `pending` until one begins.
    pub fn reconcile_state(&self) -> SmelterHealthReconcile {
        self.inner.state().reconcile.clone()
    }

    /// Its health, as the endpoint answers it, asked afresh each time it is
    /// called, for as long as whoever asks holds it: of the knowledge base
    /// `kb`, and with the index as it was held to its stamp when it started.
    /// What it answers is what the Smelter holds; nothing is asked of anything
    /// else to answer it.
    pub fn health(
        &self,
        kb: KbDid,
        index: SmelterHealthIndex,
    ) -> impl Fn() -> SmelterHealth + Send + Sync + 'static {
        let inner = self.inner.clone();
        let transport = self.transport.clone();
        move || {
            let stream: ConnectionState = *transport.state().borrow();
            let following = inner.following.said();
            let (events_processed, reconcile) = {
                let state = inner.state();
                (state.events_processed, state.reconcile.clone())
            };
            SmelterHealth::new(
                kb.clone(),
                stream,
                following,
                events_processed,
                reconcile,
                index.clone(),
            )
        }
    }

    /// Find where the index and the anchored-text store differ from the
    /// catalog, and mend it (protocol/contract/SMELTER.md § Reconcile): how a
    /// resource with no cursor starts. One asked for while another runs
    /// waits for it.
    pub async fn reconcile(&self) -> Result<SmelterReconcileSummary, Failed> {
        self.inner.reconcile().await
    }

    /// Wait until a sweep of the record has taken each resource up to what
    /// the record held: its start's reconcile among it.
    pub async fn swept(&self) {
        self.inner.following.swept().await;
    }

    /// Wait until every command it was delivered is answered and every event
    /// it was handed taken. What a test waits on: a Smelter that is
    /// following is never done.
    pub async fn settled(&self) {
        let mut waiting = self.commanded.subscribe();
        // The sender lives as long as the Smelter does.
        let _ = waiting.wait_for(|waiting| *waiting == 0).await;
        self.inner.following.settled().await;
    }
}

impl<K: Kit> Inner<K> {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("no Smelter's state is left half-changed")
    }

    // ── Following ──────────────────────────────────────────────────────

    /// A frame of a channel of the record is a hint for the follower.
    fn delivered(&self, frame: &Frame) {
        match follower::recorded(frame) {
            None => {}
            Some(Ok(event)) => self.following.delivered(event),
            Some(Err(unread)) => Inner::<K>::unrecorded(&frame.bus_frame.channel, &unread),
        }
    }

    /// Say that a frame on a channel of the record carries no recorded event,
    /// and pass it by. The record holds the event: the follower reads it
    /// there if a later one shows it was missed.
    fn unrecorded(channel: &str, unread: &str) {
        xynolog_logging::error(
            "A frame on a channel of the record carries no recorded event",
            json!({"channel": channel, "error": unread}),
        );
    }

    /// Take a run of one resource's events, in order, and answer how many it
    /// refused as recorded. A turn that fails is logged once for each of its
    /// events, and stops the run where it is: what was taken before it stays
    /// taken, and the resource's later events wait for the next sweep.
    async fn take(&self, run: &[StoredEventResponse]) -> Result<u64, Unfinished> {
        let Some(resource) = run.first().and_then(|event| event.resource_id.clone()) else {
            return Err(Unfinished {
                taken: 0,
                refused: 0,
                cause: Box::new(Failed::NoResource),
            });
        };
        if let Some(moved) = self.state().moved.as_mut() {
            moved.insert(resource.clone());
        }
        let (mut taken, mut refused) = (0, 0);
        for turn in turns(run) {
            match self.apply(&resource, turn).await {
                Ok(took) => {
                    taken += turn.len();
                    refused += took.refused;
                    self.state().events_processed += took.applied;
                }
                Err(failure) => {
                    for event in turn {
                        said::event_failed(&resource, event, &failure).write();
                    }
                    return Err(Unfinished {
                        taken,
                        refused,
                        cause: Box::new(failure),
                    });
                }
            }
        }
        Ok(refused)
    }

    /// Take out every point of a resource and of the annotations on it,
    /// before its record is taken again from its first event.
    async fn forget(&self, log: &str) -> Result<(), Failed> {
        let resource = ResourceId::new(log).map_err(|_| Failed::NoResource)?;
        self.index.delete_resource_vectors(&resource).await?;
        self.index
            .delete_annotation_vectors_for_resource(&resource)
            .await?;
        xynolog_logging::info(
            "Took out a resource's points, to take its record again from its first event",
            json!({"resourceId": resource.as_str()}),
        );
        Ok(())
    }

    /// Say that a recorded event was refused: its payload is not its
    /// event's. It is taken as nothing.
    fn refused(event: &StoredEventResponse, unread: &str) {
        xynolog_logging::error(
            "A recorded event was refused: its payload is not its event's",
            json!({
                "type": event.r#type,
                "resourceId": event.resource_id.as_ref().map(ResourceId::as_str),
                "sequenceNumber": event.metadata.sequence_number,
                "error": unread,
            }),
        );
    }

    /// Do what an event does (protocol/contract/SMELTER.md § What each event
    /// does). `turn` is one event, or the `mark:added` events that follow one
    /// another. Which resource or annotation changed is all that is taken
    /// from an event: what a resource's points are made of is read afresh.
    async fn apply(
        &self,
        resource: &ResourceId,
        turn: &[StoredEventResponse],
    ) -> Result<Took, Failed> {
        let event = &turn[0];
        let Some(applied) = Applied::of(&event.r#type) else {
            // The record holds more kinds of event than an index is made of.
            return Ok(Took {
                applied: 0,
                refused: 0,
            });
        };
        match applied {
            Applied::Created
            | Applied::Cloned
            | Applied::Updated
            | Applied::RepresentationAdded => {
                self.index_resource(resource).await?;
            }
            Applied::Archived => {
                self.index.delete_resource_vectors(resource).await?;
                // The annotations on an archived resource are not to be found either, and a start takes
                // their points out: taken out here, what is followed and what a start plans come to the same.
                self.index
                    .delete_annotation_vectors_for_resource(resource)
                    .await?;
                xynolog_logging::info(
                    "Deleted vectors for archived resource",
                    json!({"resourceId": resource.as_str()}),
                );
            }
            Applied::Unarchived => {
                // What the archiving took out, made again from what the record holds now. The resource comes
                // first: an annotation's point reads the mark of text read from pixels off the resource's
                // points.
                self.index_resource(resource).await?;
                let annotations = self.reads.annotations(resource).await?;
                self.index_annotations(resource, &annotations).await?;
            }
            Applied::MarkAdded => {
                let mut annotations = Vec::new();
                for added in turn {
                    match own::<AnnotationAddedPayload>(added) {
                        Ok(payload) => annotations.push(payload.annotation),
                        Err(unread) => Inner::<K>::refused(added, &unread),
                    }
                }
                // An annotation has a point only on a resource of the catalog, which an archived one is not: a
                // start takes such a point out, so none is made here. One that quotes no text has no point
                // whatever its resource is, and nothing is asked for it.
                if annotations.iter().any(quotes_text) && !self.reads.archived(resource).await? {
                    self.index_annotations(resource, &annotations).await?;
                }
                let applied = annotations.len() as u64;
                return Ok(Took {
                    applied,
                    refused: turn.len() as u64 - applied,
                });
            }
            Applied::BodyUpdated => match own::<AnnotationBodyUpdatedPayload>(event) {
                Ok(payload) => {
                    self.restamp_annotations(resource, &[payload.annotation_id])
                        .await?;
                }
                Err(unread) => {
                    Inner::<K>::refused(event, &unread);
                    return Ok(Took {
                        applied: 0,
                        refused: 1,
                    });
                }
            },
            Applied::MarkRemoved => match own::<AnnotationRemovedPayload>(event) {
                Ok(payload) => self.unindex_annotation(&payload.annotation_id).await?,
                Err(unread) => {
                    Inner::<K>::refused(event, &unread);
                    return Ok(Took {
                        applied: 0,
                        refused: 1,
                    });
                }
            },
            Applied::EntityTagAdded | Applied::EntityTagRemoved => self.restamp(resource).await?,
        }
        Ok(Took {
            applied: 1,
            refused: 0,
        })
    }

    // ── Indexing a resource ────────────────────────────────────────────

    /// Make a resource's points from its bytes as they are now, and signal
    /// the decision. Nothing is answered for one that was indexed.
    ///
    /// Every chunk is embedded before any point is written, so a resource
    /// whose chunks could not all be embedded keeps the points it had. A PDF
    /// is indexed in a PDF turn, from reading its bytes to writing its
    /// points. A read of its description that fails is a failure: points
    /// written with no entity types would be found by a search that was to
    /// leave the resource out.
    async fn index_resource(&self, resource: &ResourceId) -> Result<Option<Concluded>, Failed> {
        let described = self.reads.described(resource).await?;
        if a_pdf(&described) {
            let _turn = self.pdf_turn().await?;
            let read = self.text_of(resource, true).await?;
            return self.indexed(resource, &described, read).await;
        }
        match self.text_of(resource, false).await? {
            Read::OutsideTurn => {
                let _turn = self.pdf_turn().await?;
                let read = self.text_of(resource, true).await?;
                self.indexed(resource, &described, read).await
            }
            read => self.indexed(resource, &described, read).await,
        }
    }

    async fn pdf_turn(&self) -> Result<tokio::sync::SemaphorePermit<'_>, Failed> {
        self.pdf_turns.acquire().await.map_err(|_| Failed::Stopping)
    }

    /// Index a resource whose description is `described` from what reading
    /// its bytes came to.
    async fn indexed(
        &self,
        resource: &ResourceId,
        described: &ResourceDescriptor,
        read: Read,
    ) -> Result<Option<Concluded>, Failed> {
        let (text, checksum, content_type, machine_read) = match read {
            Read::Text {
                text,
                checksum,
                content_type,
                machine_read,
            } => (text, checksum, content_type, machine_read),
            Read::Declined(declined) => {
                return self
                    .conclude(resource, Unindexed::Declined(declined))
                    .await
                    .map(Some);
            }
            Read::Unread(unread) => {
                return self
                    .conclude(resource, Unindexed::Unread(unread))
                    .await
                    .map(Some);
            }
            Read::OutsideTurn => {
                unreachable!("bytes read in a PDF turn are never read outside one")
            }
        };
        let chunks = chunk_text(&text, &self.chunking);
        let types = resource_entity_types(described).to_vec();
        let embeddings = self.embedded(&chunks).await?;
        let points: Vec<EmbeddingChunk> = chunks
            .into_iter()
            .zip(embeddings)
            .enumerate()
            .map(|(index, (text, embedding))| EmbeddingChunk {
                chunk_index: u32::try_from(index)
                    .expect("a resource's chunks are counted in a u32"),
                text,
                embedding,
            })
            .collect();
        self.index
            .upsert_resource_vectors(
                resource,
                &points,
                &checksum,
                &content_type,
                &types,
                machine_read,
            )
            .await?;
        self.settle(SmeltSettled {
            resource_id: resource.clone(),
            content_checksum: checksum,
            outcome: SmeltSettledOutcome::Indexed,
            reason: None,
        })
        .await;
        xynolog_logging::info(
            "Indexed resource",
            json!({"resourceId": resource.as_str(), "chunks": points.len(), "residentBytes": resident_bytes()}),
        );
        Ok(None)
    }

    /// The vectors of `texts`, one for each, in their order.
    async fn embedded(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, Failed> {
        let embeddings = self.provider.embed_documents(texts).await?;
        if embeddings.len() != texts.len() {
            return Err(Failed::Vectors {
                texts: texts.len(),
                vectors: embeddings.len(),
            });
        }
        Ok(embeddings)
    }

    /// A resource's text, from its bytes as they are stored now; or why there
    /// is none to index.
    ///
    /// The bytes are read and their checksum taken before anything is
    /// decided, so whatever is decided is said of those bytes. The content
    /// type says where the text comes from: decoded from the bytes, derived
    /// from a PDF, or nowhere. A PDF's bytes read outside a PDF turn are let
    /// go of, and that is answered: they are read again in the turn.
    async fn text_of(&self, resource: &ResourceId, in_turn: bool) -> Result<Read, Failed> {
        let Content { data, content_type } = match self.archivist.read(resource).await {
            Ok(content) => content,
            Err(unread) => return Ok(Read::Unread(unread)),
        };
        let checksum = checksum_of(&data);
        let declined = |reason| {
            Read::Declined(Declined {
                checksum: checksum.clone(),
                content_type: content_type.clone(),
                reason,
            })
        };
        let (text, machine_read) = match text_source_of(&content_type) {
            TextSource::None => return Ok(declined(SmeltSettledReason::NoExtractor)),
            TextSource::Decode => (
                decode_representation(&data, &content_type).map_err(Failed::Undecoded)?,
                false,
            ),
            TextSource::PdfTextLayer => {
                if !in_turn {
                    return Ok(Read::OutsideTurn);
                }
                match self.derived(resource, &checksum, data).await? {
                    ExtractionOutcome::ExtractionDeclined(refused) => {
                        return Ok(declined(settled_reason(refused.declined)));
                    }
                    ExtractionOutcome::ExtractedText(derived) => {
                        if let Some(confidence) = derived
                            .ocr_confidence
                            .as_ref()
                            .filter(|confidence| confidence.low_confidence_words > 0)
                        {
                            // How well the pixels were read, which no reader of the index can work out again.
                            xynolog_logging::info(
                                "OCR read words it was unsure of",
                                json!({
                                    "resourceId": resource.as_str(),
                                    "contentType": content_type,
                                    "mean": confidence.mean,
                                    "lowConfidenceWords": confidence.low_confidence_words,
                                    "totalWords": confidence.total_words,
                                }),
                            );
                        }
                        if let Some(unread) = derived
                            .unread_pages
                            .as_ref()
                            .filter(|pages| !pages.is_empty())
                        {
                            // The resource is indexed, and a search cannot see these pages.
                            xynolog_logging::info(
                                "Partial extraction coverage",
                                json!({
                                    "resourceId": resource.as_str(),
                                    "contentType": content_type,
                                    "unreadPages": unread,
                                }),
                            );
                        }
                        (derived.text, derived.method == ExtractionMethod::Ocr)
                    }
                }
            }
        };
        if text.trim().is_empty() {
            return Ok(declined(SmeltSettledReason::Empty));
        }
        Ok(Read::Text {
            text,
            checksum,
            content_type,
            machine_read,
        })
    }

    /// What deriving a PDF's text comes to, for a resource's bytes of this
    /// checksum: the stored outcome, or derived and stored. Bytes whose
    /// outcome is stored are not derived again, a decline no more than a
    /// text. An outcome that cannot be stored is still the outcome: the entry
    /// is found missing when the Smelter next starts.
    async fn derived(
        &self,
        resource: &ResourceId,
        checksum: &str,
        data: Vec<u8>,
    ) -> Result<ExtractionOutcome, Failed> {
        if let Some(held) = self.anchored.read(resource, checksum).await {
            return Ok(held);
        }
        let outcome = self.extractor.extract(data).await?;
        if let Err(unkept) = self.anchored.write(resource, checksum, &outcome).await {
            xynolog_logging::warn(
                "An anchored-text entry could not be written",
                json!({"resourceId": resource.as_str(), "contentChecksum": checksum, "error": unkept.to_string()}),
            );
        }
        Ok(outcome)
    }

    /// Signal a decision on `smelt:settled`. A signal that cannot be sent
    /// undoes nothing: whoever waits is left to the end of its own wait.
    async fn settle(&self, settled: SmeltSettled) {
        let sent = self
            .reads
            .bus()
            .emit::<channels::SmeltSettled>(&settled, Envelope::default())
            .await;
        if let Err(unsent) = sent {
            xynolog_logging::warn(
                "Failed to emit smelt:settled",
                json!({
                    "resourceId": settled.resource_id.as_str(),
                    "outcome": settled.outcome.as_str(),
                    "error": said::words_of(&unsent),
                }),
            );
        }
    }

    /// Rewrite the entity types on a resource's points to the resource's
    /// entity types as they now are. Nothing is embedded.
    async fn restamp(&self, resource: &ResourceId) -> Result<(), Failed> {
        let types = self.reads.entity_types(resource).await?;
        self.index
            .update_resource_entity_types(resource, &types)
            .await?;
        xynolog_logging::info(
            "Restamped resource entity types",
            json!({"resourceId": resource.as_str(), "entityTypes": types}),
        );
        Ok(())
    }

    /// Take out the points of a resource that is none of the catalog's
    /// resources with text, or what is remembered of its decline.
    async fn purge(&self, resource: &ResourceId) -> Result<(), Failed> {
        self.index.delete_resource_vectors(resource).await?;
        xynolog_logging::info(
            "Reconcile deleted orphan resource vectors",
            json!({"resourceId": resource.as_str()}),
        );
        Ok(())
    }

    /// Derive a resource's anchored text where the store has no entry for
    /// its bytes, and store it.
    ///
    /// The entry is filed under the checksum of the bytes read here, and not
    /// under the one the catalog stated: bytes that changed since are
    /// described by the entry they get. Nothing is embedded, the index is not
    /// touched and nothing is signalled. An entry that is there is kept.
    ///
    /// Fails where the bytes cannot be read and where the entry cannot be
    /// written: here the entry is the work, so a rebuild that could not store
    /// one says so. It is done in a PDF turn: what is re-anchored is a PDF as
    /// the catalog states it, or a resource a rebuild named, which holds the
    /// turn for as long as it takes to find it has no PDF.
    async fn reanchor(&self, resource: &ResourceId) -> Result<(), Failed> {
        let _turn = self.pdf_turn().await?;
        let content = self.archivist.read(resource).await?;
        if !yields_geometry_of(&content.content_type) {
            // Planned from what the catalog said, which the bytes no longer are: there is nothing to derive.
            xynolog_logging::info(
                "Re-anchor found no text with places on a page",
                json!({"resourceId": resource.as_str(), "contentType": content.content_type}),
            );
            return Ok(());
        }
        let checksum = checksum_of(&content.data);
        if self.anchored.read(resource, &checksum).await.is_some() {
            return Ok(());
        }
        let outcome = self.extractor.extract(content.data).await?;
        self.anchored.write(resource, &checksum, &outcome).await?;
        let kind = match outcome {
            ExtractionOutcome::ExtractedText(_) => "extracted",
            ExtractionOutcome::ExtractionDeclined(_) => "declined",
        };
        xynolog_logging::info(
            "Re-anchored resource",
            json!({
                "resourceId": resource.as_str(),
                "contentChecksum": checksum,
                "outcome": kind,
                "residentBytes": resident_bytes(),
            }),
        );
        Ok(())
    }

    // ── Indexing an annotation ─────────────────────────────────────────

    /// Make the point of each annotation of one resource that quotes text.
    /// One that quotes none, or only white space, has no point.
    ///
    /// The quotes are embedded in one batch, and so in as few requests as the
    /// provider makes of them. Each point carries the mark of text read from
    /// pixels its resource's points carry now: an annotation quotes its
    /// resource's text, and the mark is not worked out again.
    async fn index_annotations(
        &self,
        resource: &ResourceId,
        annotations: &[Annotation],
    ) -> Result<(), Failed> {
        let quoting: Vec<&Annotation> = annotations
            .iter()
            .filter(|annotation| quotes_text(annotation))
            .collect();
        if quoting.is_empty() {
            return Ok(());
        }
        let quotes: Vec<String> = quoting
            .iter()
            .map(|annotation| xynolog::annotations::annotation_exact_text(annotation).to_owned())
            .collect();
        let embeddings = self.embedded(&quotes).await?;
        let machine_read = self
            .index
            .get_resource_stamp(resource)
            .await?
            .is_some_and(|stamp| stamp.machine_read);
        for ((annotation, quote), embedding) in quoting.into_iter().zip(quotes).zip(embeddings) {
            let payload = AnnotationPayload {
                annotation_id: annotation.id.clone(),
                resource_id: resource.clone(),
                motivation: annotation.motivation,
                entity_types: entity_types_of(annotation),
                exact_text: quote,
                machine_read,
            };
            self.index
                .upsert_annotation_vector(&embedding, &payload)
                .await?;
            xynolog_logging::info(
                "Indexed annotation",
                json!({"annotationId": annotation.id.as_str()}),
            );
        }
        Ok(())
    }

    /// Rewrite the entity types on the points of these annotations of one
    /// resource to those each one's body states now. Nothing is embedded: a
    /// body changes nothing an annotation quotes. An annotation the Archivist
    /// no longer answers is passed by, and one that has no point is left with
    /// none.
    async fn restamp_annotations(
        &self,
        resource: &ResourceId,
        wanted: &[AnnotationId],
    ) -> Result<(), Failed> {
        for annotation in self.reads.annotations(resource).await? {
            if wanted.contains(&annotation.id) {
                let types = entity_types_of(&annotation);
                self.index
                    .update_annotation_entity_types(&annotation.id, &types)
                    .await?;
                xynolog_logging::info(
                    "Restamped annotation entity types",
                    json!({"annotationId": annotation.id.as_str(), "entityTypes": types}),
                );
            }
        }
        Ok(())
    }

    /// Take an annotation's point out. Taking out one that is not there
    /// changes nothing.
    async fn unindex_annotation(&self, annotation: &AnnotationId) -> Result<(), Failed> {
        self.index.delete_annotation_vector(annotation).await?;
        xynolog_logging::info(
            "Deleted annotation vector",
            json!({"annotationId": annotation.as_str()}),
        );
        Ok(())
    }

    // ── Reconcile ──────────────────────────────────────────────────────

    /// See `Smelter::reconcile`. Run once it is following, so that nothing
    /// falls between what this reads and what is taken. What it plans is done
    /// in the lanes, in turn with what is taken, and a resource's bytes are
    /// read afresh when its turn comes: what was planned from an old read
    /// never puts back bytes a later event replaced.
    async fn reconcile(self: &Arc<Self>) -> Result<SmelterReconcileSummary, Failed> {
        let _one = self.reconciling.lock().await;
        {
            let mut state = self.state();
            state.reconcile = SmelterHealthReconcile::new(SmelterHealthReconcilePhase::Running);
            // Before anything is read: an event taken from here on may be one the reads did not see.
            state.moved = Some(BTreeSet::new());
        }
        let reconciled = self.reconciled().await;
        let mut state = self.state();
        state.moved = None;
        match reconciled {
            Err(failure) => {
                state.reconcile = SmelterHealthReconcile {
                    phase: SmelterHealthReconcilePhase::Failed,
                    summary: None,
                    error: Some(failure.to_string()),
                };
                xynolog_logging::error(
                    "Reconcile failed",
                    json!({"error": said::words_of(&failure)}),
                );
                Err(failure)
            }
            Ok(summary) => {
                state.reconcile = SmelterHealthReconcile {
                    phase: SmelterHealthReconcilePhase::Done,
                    summary: Some(summary.clone()),
                    error: None,
                };
                xynolog_logging::info("Reconcile complete", json!(summary));
                Ok(summary)
            }
        }
    }

    async fn reconciled(self: &Arc<Self>) -> Result<SmelterReconcileSummary, Failed> {
        // The index is read before the catalog: a resource indexed while this runs is then never taken for
        // one that should not be there. The store's keys are one read, and no entry is opened.
        let (resources_held, declined, annotations_held, anchored) = tokio::try_join!(
            async {
                self.index
                    .list_resource_stamps()
                    .await
                    .map_err(Failed::from)
            },
            async { self.index.list_declined().await.map_err(Failed::from) },
            async {
                self.index
                    .list_annotation_stamps()
                    .await
                    .map_err(Failed::from)
            },
            async { self.anchored.list().await.map_err(Failed::from) },
        )?;
        let resources = self.reads.resources().await?;
        xynolog_logging::info(
            "Reconcile started",
            json!({
                "indexedResources": resources_held.len(),
                "declinedResources": declined.len(),
                "indexedAnnotations": annotations_held.len(),
                "anchoredEntries": anchored.len(),
                "liveResources": resources.len(),
            }),
        );
        let embeddable = classify_embeddable(&resources);
        // Every resource of the catalog is asked for its annotations, and not only those with text: a point
        // is taken out when its annotation is on none of them.
        let mut live: Vec<(ResourceId, Annotation)> = Vec::new();
        for resource in &resources {
            let on_it = self.reads.annotations(&resource.id).await?;
            live.extend(
                on_it
                    .into_iter()
                    .map(|annotation| (resource.id.clone(), annotation)),
            );
        }
        let held = HeldNow {
            resources: resources_held,
            declined,
            annotations: annotations_held,
            anchored: anchored.into_iter().collect(),
        };
        let work = plan_reconcile(&held, &embeddable, &live);
        let pieces = pieces_of(&work, &held.annotations);
        let indexing: Vec<bool> = pieces
            .iter()
            .map(|piece| matches!(piece, Piece::Index(_)))
            .collect();
        let came = self.drain(pieces).await;

        let (mut embedded, mut unavailable, mut failed) = (0, 0, 0);
        let mut skipped: BTreeMap<String, u64> = BTreeMap::new();
        for (indexes, came) in indexing.into_iter().zip(came) {
            // A piece that was not wanted when its turn came was not done, and is counted nowhere.
            if !indexes {
                continue;
            }
            match came {
                Came::Done => embedded += 1,
                Came::Failed => failed += 1,
                Came::Unwanted => {}
                Came::Concluded(concluded) => match concluded.reason() {
                    None => unavailable += 1,
                    Some(reason) => *skipped.entry(reason.as_str().to_owned()).or_default() += 1,
                },
            }
        }
        let count = |kind: fn(&Work) -> bool| work.iter().filter(|item| kind(item)).count() as u64;
        Ok(SmelterReconcileSummary {
            resources_embedded: embedded,
            resources_skipped: skipped,
            resources_unavailable: unavailable,
            resources_failed: failed,
            resources_restamped: count(|item| matches!(item, Work::Restamp(_))),
            resources_reanchored: count(|item| matches!(item, Work::Reanchor(_))),
            resource_vectors_deleted: count(|item| matches!(item, Work::Purge(_))),
            annotations_embedded: count(|item| matches!(item, Work::EmbedAnnotation { .. })),
            annotations_restamped: count(|item| matches!(item, Work::RestampAnnotation { .. })),
            annotation_vectors_deleted: count(|item| matches!(item, Work::PurgeAnnotation(_))),
            resources_eligible: embeddable.len() as u64,
            resources_indexed: self.index.list_resource_stamps().await?.len() as u64,
        })
    }

    // ── Planned work, looked at again ──────────────────────────────────

    /// Whether an event of this resource has been taken since the reconcile
    /// under way began to read. What was planned for a resource no event has
    /// been taken of is still what the record wants: an event taken later
    /// takes its turn after the piece, and mends what the piece did. What was
    /// planned for one an event has been taken of may be of a record that has
    /// moved.
    fn moved_since_planned(&self, resource: &ResourceId) -> bool {
        self.state()
            .moved
            .as_ref()
            .is_some_and(|moved| moved.contains(resource))
    }

    /// Say that a piece of planned work was not done, the record having moved
    /// since it was planned.
    fn unwanted(kind: &str, about: &str) -> Came {
        xynolog_logging::info(
            "Reconcile left planned work undone, which a later event made unwanted",
            json!({"kind": kind, "about": about}),
        );
        Came::Unwanted
    }

    /// Do one piece of planned work.
    async fn done(&self, piece: Piece) -> Result<Came, Failed> {
        let kind = piece.kind();
        match piece {
            Piece::Index(resource) => {
                // Unless it has been archived since: an archived resource has no points.
                if self.moved_since_planned(&resource) && self.reads.archived(&resource).await? {
                    return Ok(Inner::<K>::unwanted(kind, resource.as_str()));
                }
                Ok(match self.index_resource(&resource).await? {
                    None => Came::Done,
                    Some(concluded) => Came::Concluded(concluded),
                })
            }
            Piece::Restamp(resource) => self.restamp(&resource).await.map(|()| Came::Done),
            Piece::Reanchor(resource) => self.reanchor(&resource).await.map(|()| Came::Done),
            Piece::Purge(resource) => {
                // Unless it has become one of the catalog's resources with text since.
                if self.moved_since_planned(&resource) {
                    let described = self.reads.described(&resource).await?;
                    if described.archived != Some(true)
                        && !classify_embeddable(std::slice::from_ref(&described)).is_empty()
                    {
                        return Ok(Inner::<K>::unwanted(kind, resource.as_str()));
                    }
                }
                self.purge(&resource).await.map(|()| Came::Done)
            }
            Piece::IndexAnnotations(resource, planned) => {
                // Those the record still has, on a resource it still lists.
                if !self.moved_since_planned(&resource) {
                    self.index_annotations(&resource, &planned).await?;
                    return Ok(Came::Done);
                }
                if self.reads.archived(&resource).await? {
                    return Ok(Inner::<K>::unwanted(kind, resource.as_str()));
                }
                let wanted: BTreeSet<&AnnotationId> =
                    planned.iter().map(|annotation| &annotation.id).collect();
                // Each as the record has it now, which is what an event that arrived since would have indexed.
                let still: Vec<Annotation> = self
                    .reads
                    .annotations(&resource)
                    .await?
                    .into_iter()
                    .filter(|annotation| wanted.contains(&annotation.id))
                    .collect();
                let kept: BTreeSet<&AnnotationId> =
                    still.iter().map(|annotation| &annotation.id).collect();
                for gone in wanted.difference(&kept) {
                    Inner::<K>::unwanted(kind, gone.as_str());
                }
                self.index_annotations(&resource, &still).await?;
                Ok(Came::Done)
            }
            Piece::RestampAnnotations(resource, rewritten) => self
                .restamp_annotations(&resource, &rewritten)
                .await
                .map(|()| Came::Done),
            Piece::Unindex(on, annotation) => {
                // Unless the catalog has it since.
                if let Some(resource) = on.as_ref()
                    && self.moved_since_planned(resource)
                    && self.quoting_on(resource, &annotation).await?
                {
                    return Ok(Inner::<K>::unwanted(kind, annotation.as_str()));
                }
                self.unindex_annotation(&annotation)
                    .await
                    .map(|()| Came::Done)
            }
        }
    }

    /// Whether a resource of the catalog has this annotation now, quoting
    /// text: whether the annotation is to have a point.
    async fn quoting_on(
        &self,
        resource: &ResourceId,
        annotation: &AnnotationId,
    ) -> Result<bool, Failed> {
        if self.reads.archived(resource).await? {
            return Ok(false);
        }
        Ok(self
            .reads
            .annotations(resource)
            .await?
            .iter()
            .any(|held| held.id == *annotation && quotes_text(held)))
    }

    /// Do planned work, at most `WAVE` pieces at a time, each in its lane,
    /// and answer what each came to, in their order. One plan's work is done
    /// at a time: a rebuild that is commanded while a reconcile's work is
    /// being done waits for it, and the other way about.
    async fn drain(self: &Arc<Self>, pieces: Vec<Piece>) -> Vec<Came> {
        let _alone = self.draining.lock().await;
        let mut came = Vec::with_capacity(pieces.len());
        let mut pieces = pieces.into_iter().peekable();
        while pieces.peek().is_some() {
            let wave: Vec<Piece> = pieces.by_ref().take(WAVE).collect();
            came.extend(join_all(wave.into_iter().map(|piece| self.do_piece(piece))).await);
        }
        came
    }

    /// Do one piece of planned work in its lane, among the resource's runs.
    /// One that fails is logged and answered as failed.
    async fn do_piece(self: &Arc<Self>, piece: Piece) -> Came {
        let (kind, lane) = (piece.kind(), piece.lane());
        let smelter = self.clone();
        let done = self
            .following
            .in_turn(&lane, async move { smelter.done(piece).await })
            .await
            .unwrap_or(Err(Failed::Stopping));
        match done {
            Ok(came) => came,
            Err(failure) => {
                let mut said =
                    json!({"kind": kind, "about": lane, "error": said::words_of(&failure)});
                if let Failed::Embedding(xynolog_vectors::embedding::EmbeddingError::Provider(
                    refused,
                )) = &failure
                {
                    said["provider"] = json!(refused.provider);
                    said["model"] = json!(refused.model);
                    said["status"] = json!(refused.status);
                }
                xynolog_logging::error("Smelter failed to do planned work", said);
                Came::Failed
            }
        }
    }

    // ── Rebuild ────────────────────────────────────────────────────────

    /// Answer a `smelt:rebuild-anchors` (protocol/contract/SMELTER.md §
    /// Rebuild): derive anchored text again where the store has none, and
    /// answer. Nothing is deleted first, so a rebuild that fails part way has
    /// lost nothing. One that could not do every resource answers that it
    /// failed, and says how many of how many: the ones that could be done
    /// are done.
    async fn answer_rebuild(
        self: &Arc<Self>,
        carried: Result<Frame, xynolog::types::FrameRefusal>,
    ) {
        let asked = match heard::<SmeltRebuildAnchors>(carried) {
            Ok(asked) => asked,
            Err(misread) => {
                xynolog_logging::error(
                    "A frame was taken for a rebuild command that is none",
                    json!({"error": said::words_of(&misread)}),
                );
                return;
            }
        };
        let answered = self
            .reads
            .bus()
            .answer::<SmeltRebuildAnchors, _>(asked, |request| self.rebuild(request.payload))
            .await;
        if let Err(unsent) = answered {
            xynolog_logging::error(
                "The rebuild could not be answered",
                json!({"error": said::words_of(&unsent)}),
            );
        }
    }

    async fn rebuild(
        self: &Arc<Self>,
        command: SmeltRebuildAnchorsCommand,
    ) -> Result<Empty, HandlerError> {
        let scoped = command.resource_id.as_ref().map(ResourceId::as_str);
        let resources = match &command.resource_id {
            Some(resource) => vec![resource.clone()],
            None => match self.reads.resources().await {
                Ok(catalog) => classify_embeddable(&catalog)
                    .into_iter()
                    .filter(|(_, said)| said.yields_geometry)
                    .map(|(resource, _)| resource)
                    .collect(),
                Err(failure) => {
                    xynolog_logging::error(
                        "Anchored-text rebuild failed",
                        json!({"resourceId": scoped, "error": said::words_of(&failure)}),
                    );
                    return Err(HandlerError::Other(Box::new(failure)));
                }
            },
        };
        let total = resources.len();
        xynolog_logging::info(
            "Anchored-text rebuild started",
            json!({"scoped": scoped, "resources": total}),
        );
        let came = self
            .drain(resources.into_iter().map(Piece::Reanchor).collect())
            .await;
        let failed = came
            .iter()
            .filter(|came| matches!(came, Came::Failed))
            .count();
        if failed > 0 {
            return Err(HandlerError::Command(CommandError {
                code: None,
                message: said::rebuild_incomplete(failed, total),
                details: None,
            }));
        }
        xynolog_logging::info(
            "Anchored-text rebuild complete",
            json!({"scoped": scoped, "resources": total}),
        );
        Ok(Empty {})
    }
}

/// The entity types an annotation's body states.
fn entity_types_of(annotation: &Annotation) -> Vec<String> {
    xynolog::annotations::entity_types(annotation)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// The pieces a plan is done in, in the plan's order. `points` is what the
/// index said of each annotation's point when the plan was made.
///
/// Each item is a piece, but for the annotations of one resource that are
/// indexed, and those whose entity types are rewritten: each of the two is
/// one piece, where the first of them was planned. The quotes are then
/// embedded in one batch, and the Archivist is asked once.
fn pieces_of(work: &[Work], points: &BTreeMap<AnnotationId, AnnotationStamp>) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut indexing: BTreeMap<ResourceId, usize> = BTreeMap::new();
    let mut restamping: BTreeMap<ResourceId, usize> = BTreeMap::new();
    for item in work {
        match item {
            Work::Embed(resource) => pieces.push(Piece::Index(resource.clone())),
            Work::Restamp(resource) => pieces.push(Piece::Restamp(resource.clone())),
            Work::Reanchor(resource) => pieces.push(Piece::Reanchor(resource.clone())),
            Work::Purge(resource) => pieces.push(Piece::Purge(resource.clone())),
            Work::EmbedAnnotation {
                resource,
                annotation,
            } => {
                let at = *indexing.entry(resource.clone()).or_insert_with(|| {
                    pieces.push(Piece::IndexAnnotations(resource.clone(), Vec::new()));
                    pieces.len() - 1
                });
                if let Piece::IndexAnnotations(_, planned) = &mut pieces[at] {
                    planned.push((**annotation).clone());
                }
            }
            Work::RestampAnnotation {
                resource,
                annotation,
            } => {
                let at = *restamping.entry(resource.clone()).or_insert_with(|| {
                    pieces.push(Piece::RestampAnnotations(resource.clone(), Vec::new()));
                    pieces.len() - 1
                });
                if let Piece::RestampAnnotations(_, rewritten) = &mut pieces[at] {
                    rewritten.push(annotation.clone());
                }
            }
            Work::PurgeAnnotation(gone) => {
                // It takes its turn among the events of the resource its point says it is on.
                let on = points.get(gone).and_then(|point| point.resource_id.clone());
                pieces.push(Piece::Unindex(on, gone.clone()));
            }
        }
    }
    pieces
}

/// How many points the index holds, for the gauge that reports it
/// (`xynolog.vector.index.size`). A count that fails is logged, and no
/// number is answered.
pub async fn points_held<S: VectorStore>(index: &S) -> Option<u64> {
    match index.count().await {
        Ok(count) => Some(count),
        Err(failure) => {
            xynolog_logging::warn(
                "Could not count the points of the vector index",
                json!({"error": said::words_of(&failure)}),
            );
            None
        }
    }
}
