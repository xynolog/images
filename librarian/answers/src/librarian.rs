//! The Librarian: what takes each request of the bus that needs the graph,
//! the index or a model, and answers it.
//!
//! protocol/contract/LIBRARIAN.md states what it does, rule by rule. From
//! `start` to `close` it takes every frame its transport delivers, in the
//! order of delivery. A signal is noted in its fold at once and waits behind
//! no request, so a gather that is waiting for one is in hand when it comes.
//! A request is handed to what answers it, and is answered once, under its
//! correlation id and in its trace: on its result channel, or on its failure
//! channel where it fails. One that fails ends nothing.
//!
//! It reads through what it is handed (`Parts`), and the record and the
//! profiles over the bus. It knows no address and no driver.

use std::future::Future;
use std::sync::{Arc, LazyLock};
use std::task::Poll;
use std::time::Duration;

use futures::poll;
use jiff::Timestamp;
use serde_json::json;
use tokio::task::JoinHandle;
use xynolog::bus::{Bus, HandlerError, heard, reply_channels_for};
use xynolog::channels::{
    Channel, GatherLimitsRequested, GatherReferencedByRequested, GatherRequested,
    GatherResourceRequested, GatherSummaryRequested, MatchLimitsRequested, MatchResourcesRequested,
    MatchSearchRequested, Request, Response, SmeltSettled, WeaveApplied,
};
use xynolog::event_bus::EventBus;
use xynolog::service_tables::librarian_places;
use xynolog::service_texts::{
    archivist_messages_unsent_not_sent, librarian_messages_failures_busy,
};
use xynolog::timing::ClientTiming;
use xynolog::trace::continuing;
use xynolog::transport::{Frame, Transport};
use xynolog::types::{
    CommandError, ContextualSummaryResponse, Delivered, FrameRefusal, GatherAnnotationComplete,
    GatherAnnotationRequest, GatherReferencedByRequest, GatherReferencedByResult,
    GatherResourceComplete, GatherResourceRequest, GatherSummaryRequest, LibrarianHealthActorsItem,
    LibrarianPlaces, MatchResourcesRequest, MatchResourcesResult, MatchSearchRequest,
    MatchSearchResult, TraceCarrier,
};
use xynolog_graph::store::GraphReader;
use xynolog_inference::client::InferenceClient;
use xynolog_inference::limits_report::answer_limits_requests;
use xynolog_service::content::ContentReads;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::VectorReader;

use crate::asked::{AskedEmbedding, AskedGraph, AskedModel, AskedVectors, LastAsked};
use crate::gathering::{self, Ungathered};
use crate::places::{Full, Places};
use crate::progress::{SmeltProgress, WeaveProgress};
use crate::reads::AnchoredText;
use crate::record::{AWAITED, BusProfiles, BusRecord};
use crate::reference_search::{self, Unmatched};
use crate::searching;
use crate::telemetry::{GatherDegraded, SearchDegraded};
use crate::text_search::{self, Unsearched};
use crate::{annotation_gather, referenced_by, resource_gather, said, summary};

/// What a Librarian is handed. The graph and the index are connected, and
/// the transport's stream names what a Librarian reads (`channels`), before
/// it starts. Nothing it is handed is closed by it but the two folds.
pub struct Parts<G, V, E, M, C, A> {
    pub graph: Arc<G>,
    pub vectors: V,
    /// What makes the vector of a search's words.
    pub embedding: E,
    /// The models of its two actors.
    pub matcher: M,
    pub gatherer: M,
    /// What reads a resource's bytes.
    pub content: C,
    pub anchored: A,
    /// The two folds, which it tells of each signal, and stops as it stops.
    pub weave: Arc<WeaveProgress>,
    pub smelt: Arc<SmeltProgress>,
    pub transport: Arc<dyn Transport>,
    /// How long a request it makes on the bus waits.
    pub timing: ClientTiming,
    /// How long a gather of a resource waits for the Smelter, at most.
    pub settle_within: Duration,
    /// The least score a resource needs to be found by meaning.
    pub semantic_floor: f64,
}

/// The channels whose frames a Librarian takes as one stream: the requests
/// it answers itself, and the signals it follows.
const TAKEN: [&str; 8] = [
    MatchSearchRequested::NAME,
    MatchResourcesRequested::NAME,
    GatherRequested::NAME,
    GatherResourceRequested::NAME,
    GatherSummaryRequested::NAME,
    GatherReferencedByRequested::NAME,
    WeaveApplied::NAME,
    SmeltSettled::NAME,
];

/// The channels a Librarian's stream names: those it takes, the two limits
/// requests, and the replies to what it asks of the Archivist.
pub fn channels() -> Vec<&'static str> {
    let mut named = TAKEN.to_vec();
    named.extend([MatchLimitsRequested::NAME, GatherLimitsRequested::NAME]);
    named.extend(reply_channels_for(&AWAITED));
    named
}

/// A frame, or the refusal of one, as the stream carried it.
type Carried = Result<Frame, FrameRefusal>;

fn channel_of(carried: &Carried) -> &str {
    match carried {
        Ok(frame) => &frame.bus_frame.channel,
        Err(refusal) => &refusal.channel,
    }
}

/// Each frame is read as its own channel's, so this is never said.
const ANOTHERS: &str = "a frame is read as its own channel's";

/// A signal's payload. One that is not its channel's is logged and passed
/// by.
fn signalled<C: Channel>(carried: Carried) -> Option<C::Payload> {
    heard::<C>(carried)
        .expect(ANOTHERS)
        .inspect_err(|refusal| said::signal_malformed(refusal).write())
        .ok()
        .map(|signal| signal.payload)
}

/// What a Librarian's tasks work with.
struct Working<G, V, E, M, C, A> {
    graph: AskedGraph<G>,
    vectors: AskedVectors<V>,
    embedding: AskedEmbedding<E>,
    matcher: AskedModel<M>,
    gatherer: AskedModel<M>,
    content: C,
    anchored: A,
    weave: Arc<WeaveProgress>,
    smelt: Arc<SmeltProgress>,
    record: BusRecord,
    profiles: BusProfiles,
    settle_within: Duration,
    semantic_floor: f64,
    bus: Bus,
    places: Places,
}

impl<G, V, E, M, C, A> Working<G, V, E, M, C, A>
where
    G: GraphReader + 'static,
    V: VectorReader + 'static,
    E: EmbeddingProvider + 'static,
    M: InferenceClient + 'static,
    C: ContentReads + 'static,
    A: AnchoredText + 'static,
{
    fn gathered_by(&self) -> GatheredBy<'_, G, V, M, C, A> {
        gathering::Sources {
            record: &self.record,
            content: &self.content,
            anchored: &self.anchored,
            graph: &self.graph,
            weave: &*self.weave,
            vectors: &self.vectors,
            model: &self.gatherer,
            degraded: &GatherDegraded,
        }
    }

    fn searched_by(
        &self,
    ) -> searching::Sources<
        '_,
        AskedGraph<G>,
        BusRecord,
        AskedVectors<V>,
        AskedEmbedding<E>,
        BusProfiles,
        SearchDegraded,
    > {
        searching::Sources {
            graph: &self.graph,
            record: &self.record,
            vectors: &self.vectors,
            embedding: &self.embedding,
            profiles: &self.profiles,
            degraded: &SearchDegraded,
        }
    }

    /// Take what the stream carried on one of the channels `TAKEN` names.
    fn take(self: &Arc<Self>, carried: Carried) {
        match channel_of(&carried) {
            WeaveApplied::NAME => {
                if let Some(applied) = signalled::<WeaveApplied>(carried) {
                    self.weave
                        .noted(&applied.resource_id, applied.sequence_number);
                }
            }
            SmeltSettled::NAME => {
                if let Some(settled) = signalled::<SmeltSettled>(carried) {
                    self.smelt.noted(
                        &settled.resource_id,
                        &settled.content_checksum,
                        settled.outcome,
                    );
                }
            }
            GatherRequested::NAME => self.put::<GatherRequested, _, _>(
                carried,
                |asked| Some(asked.resource_id.as_str()),
                Self::gathered_around_annotation,
            ),
            GatherResourceRequested::NAME => self.put::<GatherResourceRequested, _, _>(
                carried,
                |asked| Some(asked.resource_id.as_str()),
                Self::gathered_around_resource,
            ),
            GatherSummaryRequested::NAME => {
                self.put::<GatherSummaryRequested, _, _>(carried, |_| None, Self::summarized);
            }
            GatherReferencedByRequested::NAME => self.put::<GatherReferencedByRequested, _, _>(
                carried,
                |_| None,
                Self::referring_found,
            ),
            MatchSearchRequested::NAME => {
                self.put::<MatchSearchRequested, _, _>(carried, |_| None, Self::references_found)
            }
            MatchResourcesRequested::NAME => {
                self.put::<MatchResourcesRequested, _, _>(carried, |_| None, Self::text_found);
            }
            other => unreachable!("{other} is not a channel a Librarian takes frames of"),
        }
    }

    /// Give a request of `R` a place among those of its channel, to be
    /// answered by `handle`, or say that there is none. `turn` says what the
    /// requests of its channel take their turns by; with nothing said, and
    /// for a request that is not its channel's, it waits for a place alone.
    fn put<R, Fut, F>(
        self: &Arc<Self>,
        carried: Carried,
        turn: impl FnOnce(&R::Payload) -> Option<&str>,
        handle: impl FnOnce(Arc<Self>, R::Payload) -> Fut + Send + 'static,
    ) where
        R: Request,
        R::Payload: Clone + Sync,
        <R::Result as Channel>::Payload: Sync,
        <R::Failure as Channel>::Payload: Sync,
        Fut: Future<Output = Result<<R::Result as Channel>::Payload, F>> + Send + 'static,
        F: std::error::Error + Send + Sync + 'static,
    {
        let asked = heard::<R>(carried)
            .expect(ANOTHERS)
            .inspect_err(|refusal| said::request_malformed(refusal).write());
        let turn = asked.as_ref().ok().and_then(|asked| turn(&asked.payload));
        let turn = turn.map(ToOwned::to_owned);
        let working = self.clone();
        self.places.put(R::NAME, turn.as_deref(), |place| {
            working.answer::<R, _, _>(asked, place, handle)
        });
    }

    /// Answer one request, as `Bus::answer` answers one: one that has no
    /// `place` with the failure that says so. Where its answer
    /// cannot be sent, whoever asked is told so on the failure channel, and
    /// does not wait for what will not come.
    async fn answer<R, Fut, F>(
        self: Arc<Self>,
        asked: Result<Delivered<R::Payload>, FrameRefusal>,
        place: Result<(), Full>,
        handle: impl FnOnce(Arc<Self>, R::Payload) -> Fut + Send,
    ) where
        R: Request,
        R::Payload: Clone + Sync,
        <R::Result as Channel>::Payload: Sync,
        <R::Failure as Channel>::Payload: Sync,
        Fut: Future<Output = Result<<R::Result as Channel>::Payload, F>> + Send,
        F: std::error::Error + Send + Sync + 'static,
    {
        let correlation_id = match &asked {
            Ok(request) => request.correlation_id.clone(),
            Err(refusal) => refusal.correlation_id.clone(),
        };
        let of_request = |error: String| json!({"channel": R::NAME, "correlationId": correlation_id, "error": error});
        let failed = |error: String| {
            xynolog_logging::error(
                "A request failed, and is answered on its failure channel",
                of_request(error),
            );
        };
        let mut answered = None;
        let sent = self
            .bus
            .answer::<R, _>(asked, |request| async {
                if place == Err(Full) {
                    let busy = busy(R::NAME);
                    failed(busy.clone());
                    return Err(HandlerError::Command(CommandError::new(busy)));
                }
                let again = request.clone();
                match Box::pin(handle(self.clone(), request.payload)).await {
                    Ok(reply) => {
                        answered = Some(again);
                        Ok(reply)
                    }
                    Err(failure) => {
                        failed(xynolog_logging::chain(&failure));
                        Err(HandlerError::from(failure))
                    }
                }
            })
            .await;
        let Err(unsent) = sent else {
            return;
        };
        let trace: Option<TraceCarrier> = answered.as_ref().and_then(|asked| asked.trace.clone());
        continuing(trace.as_ref(), async {
            said::reply_unsent(
                R::NAME,
                correlation_id.as_deref(),
                &xynolog_logging::chain(&unsent),
            )
            .write();
            // A failure that could not be sent is not answered again.
            let Some(asked) = answered else {
                return;
            };
            let message = archivist_messages_unsent_not_sent(&unsent.to_string());
            let told = self
                .bus
                .answer::<R, _>(Ok(asked), |_| async {
                    Err(HandlerError::Command(CommandError::new(message)))
                })
                .await;
            if let Err(untold) = told {
                said::failure_unsent(
                    R::NAME,
                    correlation_id.as_deref(),
                    &xynolog_logging::chain(&untold),
                )
                .write();
            }
        })
        .await;
    }

    async fn gathered_around_annotation(
        self: Arc<Self>,
        request: GatherAnnotationRequest,
    ) -> Result<GatherAnnotationComplete, Ungathered> {
        let sources = self.gathered_by();
        let response = annotation_gather::gather(&request, &sources, &self.embedding).await?;
        Ok(GatherAnnotationComplete {
            annotation_id: request.annotation_id,
            response,
        })
    }

    async fn gathered_around_resource(
        self: Arc<Self>,
        request: GatherResourceRequest,
    ) -> Result<GatherResourceComplete, Ungathered> {
        let sources = self.gathered_by();
        let response =
            resource_gather::gather(&request, &sources, &*self.smelt, self.settle_within).await?;
        Ok(GatherResourceComplete {
            resource_id: request.resource_id,
            response,
        })
    }

    async fn summarized(
        self: Arc<Self>,
        request: GatherSummaryRequest,
    ) -> Result<Response<ContextualSummaryResponse>, Ungathered> {
        let response = summary::summarize(
            &request,
            &self.record,
            &self.content,
            &self.anchored,
            &self.gatherer,
        )
        .await?;
        Ok(Response { response })
    }

    async fn referring_found(
        self: Arc<Self>,
        request: GatherReferencedByRequest,
    ) -> Result<GatherReferencedByResult, Ungathered> {
        let response = referenced_by::answer(&request, &self.graph, &self.record).await?;
        Ok(GatherReferencedByResult { response })
    }

    async fn references_found(
        self: Arc<Self>,
        request: MatchSearchRequest,
    ) -> Result<MatchSearchResult, Unmatched> {
        let sources = self.searched_by();
        reference_search::search(&request, &sources, &self.matcher, Timestamp::now()).await
    }

    async fn text_found(
        self: Arc<Self>,
        request: MatchResourcesRequest,
    ) -> Result<MatchResourcesResult, Unsearched> {
        let sources = self.searched_by();
        text_search::answer(&request, &sources, &self.content, self.semantic_floor).await
    }
}

/// What a request is told that no place is left for.
fn busy(channel: &str) -> String {
    librarian_messages_failures_busy(&PLACES.waiting.to_string(), channel)
}

/// What a gather reads by.
type GatheredBy<'a, G, V, M, C, A> = gathering::Sources<
    'a,
    BusRecord,
    C,
    A,
    AskedGraph<G>,
    WeaveProgress,
    AskedVectors<V>,
    AskedModel<M>,
    GatherDegraded,
>;

/// How many requests of each channel are in hand at once, and how many more
/// wait.
static PLACES: LazyLock<LibrarianPlaces> = LazyLock::new(|| {
    librarian_places().expect("the SDK holds the table of the Librarian's places")
});

/// A Librarian, taking frames from `start` until `close`.
pub struct Librarian {
    places: Places,
    last: Arc<LastAsked>,
    weave: Arc<WeaveProgress>,
    smelt: Arc<SmeltProgress>,
    doing: Vec<JoinHandle<()>>,
}

/// Begin `listening`, up to where it first waits, and leave it to go on.
async fn begun(listening: impl Future<Output = ()> + Send + 'static) -> JoinHandle<()> {
    let mut listening = Box::pin(listening);
    let Poll::Pending = poll!(listening.as_mut()) else {
        panic!("a Librarian stopped listening as it began");
    };
    tokio::spawn(listening)
}

impl Librarian {
    /// Start a Librarian of `parts`: once this is done, every frame its
    /// transport delivers is taken.
    pub async fn start<G, V, E, M, C, A>(parts: Parts<G, V, E, M, C, A>) -> Librarian
    where
        G: GraphReader + 'static,
        V: VectorReader + 'static,
        E: EmbeddingProvider + 'static,
        M: InferenceClient + 'static,
        C: ContentReads + 'static,
        A: AnchoredText + 'static,
    {
        let bus = Bus::new(parts.transport.clone(), parts.timing);
        let places = Places::new(PLACES.at_once as usize, PLACES.waiting as usize);
        let last = Arc::new(LastAsked::default());
        let working = Arc::new(Working {
            graph: AskedGraph::new(parts.graph, last.clone()),
            vectors: AskedVectors::new(parts.vectors, last.clone()),
            embedding: AskedEmbedding::new(parts.embedding, last.clone()),
            matcher: AskedModel::new(
                parts.matcher,
                LibrarianHealthActorsItem::Matcher,
                last.clone(),
            ),
            gatherer: AskedModel::new(
                parts.gatherer,
                LibrarianHealthActorsItem::Gatherer,
                last.clone(),
            ),
            content: parts.content,
            anchored: parts.anchored,
            weave: parts.weave.clone(),
            smelt: parts.smelt.clone(),
            record: BusRecord::new(bus.clone()),
            profiles: BusProfiles::new(bus.clone()),
            settle_within: parts.settle_within,
            semantic_floor: parts.semantic_floor,
            bus,
            places: places.clone(),
        });

        // One stream of every channel it takes, in the order of delivery.
        let delivered = Arc::new(EventBus::new());
        let mut frames = delivered.frames_among(&TAKEN);
        parts.transport.bridge_into(delivered.clone());
        let taking = working.clone();
        let taken = tokio::spawn(async move {
            // The bus frames are relayed into lives as long as its reader does.
            let _relayed = delivered;
            while let Some(carried) = frames.next().await {
                match carried {
                    Ok(carried) => taking.take(carried),
                    Err(lagged) => xynolog_logging::warn(
                        "The Librarian fell behind its stream and frames were lost: a request among them is not answered, and a wait for a signal among them runs to its bound",
                        json!({"error": lagged.to_string()}),
                    ),
                }
            }
        });

        // Each actor holds its model's key, so each answers for its model's limits.
        let named = "the stream names the limits requests";
        let matching = working.clone();
        let of_matcher = begun(async move {
            let model = std::slice::from_ref(&matching.matcher);
            answer_limits_requests::<MatchLimitsRequested, _>(&matching.bus, model)
                .await
                .expect(named);
        })
        .await;
        let of_gatherer = begun(async move {
            let model = std::slice::from_ref(&working.gatherer);
            answer_limits_requests::<GatherLimitsRequested, _>(&working.bus, model)
                .await
                .expect(named);
        })
        .await;

        Librarian {
            places,
            last,
            weave: parts.weave,
            smelt: parts.smelt,
            doing: vec![taken, of_matcher, of_gatherer],
        }
    }

    /// How the last thing it asked of each store and each model ended.
    pub fn last_asked(&self) -> Arc<LastAsked> {
        self.last.clone()
    }

    /// Stop: no frame is taken any more, what is in hand is given up, and
    /// every wait on either fold is let go.
    pub async fn close(self) {
        for doing in &self.doing {
            doing.abort();
        }
        for doing in self.doing {
            // Given up on purpose: its end says nothing.
            let _ = doing.await;
        }
        self.places.aclose().await;
        self.weave.stop();
        self.smelt.stop();
    }
}
