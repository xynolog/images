//! What the tests of a job, and of the worker that claims it, share: a real
//! client over the SDK's doubles, and jobs handed over by real claims.
//!
//! The test plays the dispatcher and the record by what it gives the rig,
//! and the gateway by what it seeds: a resource's bytes, and the Smelter's
//! text of a PDF. It reads back everything that was sent. The transport's
//! stream names the channels the rig is made with and no others, so a request
//! whose reply they could not carry is refused where it is made.
//!
//! The gateway takes a millisecond over each reply, which is what lets a
//! cancellation arrive, and be read, while one is awaited.
//!
//! Behind the `testing` feature, which tests turn on and no binary does.

pub mod recorded;

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::watch;
use xynolog::bus::reply_channels_for;
use xynolog::claims::{Claims, HeldJob, JOB_CLAIM_CHANNELS, JOB_COMMIT_CHANNELS};
use xynolog::client::{ClientOptions, ClientTiming, XynologClient};
use xynolog::errors::{BusRequestError, TransportError};
use xynolog::event_bus::EventBus;
use xynolog::job_filter::job_matches_filter;
use xynolog::prelude::JobNamespace;
use xynolog::service_texts::archivist_messages_refusals_annotation_not_found;
use xynolog::testing::{FaultAction, FaultyTransport, InMemoryContent, as_id};
use xynolog::transport::{
    BoxFuture, ContentTransport, FailureListener, Failures, Frame, Frames, PendingReply,
    ResourceHold, Transport, Upload,
};
use xynolog::types::{
    AddRepresentationResponse, AnchoredTextAnswer, Annotation, Binary, BrowseAnnotationRequest,
    BusFrame, ClaimOptions, ConnectionState, Conversation, ConversationId, ConversationRunDetail,
    CreateResourceResponse, Envelope, GetAnnotationResponse, GetAnnotationsResponse,
    GetResourceResponse, InferenceLimits, Instrument, JobClaimCommand, KbDid, PutBinaryRequest,
    PutGivenTextRequest, PutMessageRequest, PutRepresentationRequest, ResourceId,
    ResourceRepresentation, ResourceRepresentationStream, RunId, TurnId,
};
use xynolog_inference::client::Limits;

/// The resource the jobs here are about.
pub const SOURCE: &str = "res-source";

/// The job a test that has one hands over.
pub const JOB: &str = "job-1";

/// How long the gateway takes over a reply, and a model over an answer.
pub const A_MOMENT: Duration = Duration::from_millis(1);

/// What a job that a test has done is said to be done with.
pub fn instrument() -> Vec<Instrument> {
    vec![Instrument {
        provider: Some("test".to_owned()),
        ..Instrument::new("test")
    }]
}

/// A model's one window, for its prompt and its answer.
pub fn window(tokens: u64) -> Limits {
    Limits {
        wire: InferenceLimits {
            accepts_temperature: None,
            ..InferenceLimits::new(tokens, tokens)
        },
        output_tokens_per_hour: None,
    }
}

// ── the gateway, the dispatcher and the record ──────────────────────────

/// A job the dispatcher has, to hand to the next claim that accepts it, or to
/// the next of all, `whatever` it accepts.
struct Queued {
    job: Value,
    whatever: bool,
}

impl Queued {
    fn is_for(&self, claim: &JobClaimCommand) -> bool {
        let described = json!({
            "jobType": self.job["metadata"]["type"],
            "params": self.job["params"],
        });
        self.whatever
            || claim
                .accepts
                .iter()
                .any(|filter| job_matches_filter(filter, &described))
    }
}

#[derive(Default)]
struct Parties {
    queue: Mutex<VecDeque<Queued>>,
    /// What every claim is refused with, where it is.
    claims_refused: Mutex<Option<Value>>,
    descriptors: Mutex<BTreeMap<String, Value>>,
    /// The annotations the record holds, by the resource and by their id.
    annotations: Mutex<BTreeMap<(String, String), Annotation>>,
    /// Every batch the record took: the resource, and its annotations.
    commits: Mutex<Vec<(String, Vec<Value>)>>,
    /// What the record refuses the next batches with: none, for one it takes.
    commit_refusals: Mutex<VecDeque<Option<Value>>>,
    /// Whether a cancellation arrives as each batch is with the record.
    cancelling: Mutex<bool>,
}

impl Parties {
    /// The place in the queue of the job the claim `asked` is handed.
    fn for_claim(&self, asked: &Map<String, Value>) -> Option<usize> {
        let claim: JobClaimCommand =
            serde_json::from_value(Value::Object(asked.clone())).expect("a claim");
        let queue = self.queue.lock().expect("the queue");
        queue.iter().position(|queued| queued.is_for(&claim))
    }

    fn handed(&self, asked: &Map<String, Value>) -> Option<Value> {
        let at = self.for_claim(asked)?;
        let queued = self.queue.lock().expect("the queue").remove(at);
        queued.map(|queued| queued.job)
    }

    /// The annotation `asked` for, where the record holds it.
    fn annotation(&self, asked: &Map<String, Value>) -> Option<Annotation> {
        let asked: BrowseAnnotationRequest =
            serde_json::from_value(Value::Object(asked.clone())).expect("a read of an annotation");
        let of = (asked.resource_id.into(), asked.annotation_id.into());
        let held = self.annotations.lock().expect("the annotations");
        held.get(&of).cloned()
    }
}

/// What the gateway answers an ask for a PDF's text with.
type Answered = Result<AnchoredTextAnswer, TransportError>;

/// What the gateway holds of resources: the SDK's double of it, except that
/// the asks for a PDF's text may be answered one by one, as a test scripts
/// them.
struct Content {
    held: InMemoryContent,
    texts: Arc<Mutex<VecDeque<Answered>>>,
}

impl ContentTransport for Content {
    fn put_binary(&self, request: PutBinaryRequest) -> Upload<CreateResourceResponse> {
        self.held.put_binary(request)
    }

    fn put_representation(
        &self,
        resource_id: &ResourceId,
        request: PutRepresentationRequest,
    ) -> Upload<AddRepresentationResponse> {
        self.held.put_representation(resource_id, request)
    }

    fn put_message(
        &self,
        conversation_id: &ConversationId,
        turn_id: &TurnId,
        request: PutMessageRequest,
    ) -> Upload<CreateResourceResponse> {
        self.held.put_message(conversation_id, turn_id, request)
    }

    fn put_given_text(&self, request: PutGivenTextRequest) -> Upload<CreateResourceResponse> {
        self.held.put_given_text(request)
    }

    fn get_binary<'a>(
        &'a self,
        resource_id: &'a ResourceId,
        checksum: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ResourceRepresentation, TransportError>> {
        self.held.get_binary(resource_id, checksum)
    }

    fn get_binary_stream<'a>(
        &'a self,
        resource_id: &'a ResourceId,
        checksum: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ResourceRepresentationStream, TransportError>> {
        self.held.get_binary_stream(resource_id, checksum)
    }

    fn get_resource_graph<'a>(
        &'a self,
        resource_id: &'a ResourceId,
    ) -> BoxFuture<'a, Result<GetResourceResponse, TransportError>> {
        self.held.get_resource_graph(resource_id)
    }

    fn get_annotations<'a>(
        &'a self,
        resource_id: &'a ResourceId,
    ) -> BoxFuture<'a, Result<GetAnnotationsResponse, TransportError>> {
        self.held.get_annotations(resource_id)
    }

    fn get_anchored_text<'a>(&'a self, resource_id: &'a ResourceId) -> BoxFuture<'a, Answered> {
        Box::pin(async move {
            // The double keeps the ask, whoever answers it.
            let held = self.held.get_anchored_text(resource_id).await;
            let scripted = self.texts.lock().expect("the answers").pop_front();
            scripted.unwrap_or(held)
        })
    }

    fn get_conversation<'a>(
        &'a self,
        conversation_id: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Conversation, TransportError>> {
        self.held.get_conversation(conversation_id)
    }

    fn get_conversation_run<'a>(
        &'a self,
        conversation_id: &'a ConversationId,
        run_id: &'a RunId,
    ) -> BoxFuture<'a, Result<ConversationRunDetail, TransportError>> {
        self.held.get_conversation_run(conversation_id, run_id)
    }
}

/// What the gateway does with the messages of one channel.
#[derive(Clone)]
enum Taking {
    /// It takes none until told to.
    Held(watch::Receiver<bool>),
    /// It refuses each, with this.
    Refused(TransportError),
}

/// The gateway: the SDK's double of it, except that the messages of a
/// channel may be held before they are taken, or refused. The double takes
/// whatever is sent on a channel that asks for no reply.
struct Gateway {
    double: FaultyTransport,
    taking: Arc<Mutex<BTreeMap<String, Taking>>>,
}

impl Transport for Gateway {
    fn base_url(&self) -> &str {
        self.double.base_url()
    }

    fn emit<'a>(
        &'a self,
        channel: &'a str,
        payload: Map<String, Value>,
        envelope: Envelope,
    ) -> BoxFuture<'a, Result<Option<u64>, TransportError>> {
        Box::pin(async move {
            let taking = self.taking.lock().expect("the gate").get(channel).cloned();
            match taking {
                Some(Taking::Refused(refusal)) => return Err(refusal),
                Some(Taking::Held(mut until)) => {
                    until.wait_for(|taken| *taken).await.expect("it is let go");
                }
                None => {}
            }
            self.double.emit(channel, payload, envelope).await
        })
    }

    fn frames(&self, channel: &str) -> Result<Frames, BusRequestError> {
        self.double.frames(channel)
    }

    fn is_subscribed(&self, channel: &str) -> bool {
        self.double.is_subscribed(channel)
    }

    fn subscribe_to_resource(&self, resource_id: &ResourceId) -> ResourceHold {
        self.double.subscribe_to_resource(resource_id)
    }

    fn state(&self) -> watch::Receiver<ConnectionState> {
        self.double.state()
    }

    fn failures(&self) -> Failures {
        self.double.failures()
    }

    fn tell_failures_to(&self, listener: FailureListener) {
        self.double.tell_failures_to(listener);
    }

    fn track_reply(&self, correlation_id: &str, reply_channels: &[&str]) -> PendingReply {
        self.double.track_reply(correlation_id, reply_channels)
    }

    fn bridge_into(&self, bus: Arc<EventBus>) {
        self.double.bridge_into(bus);
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        self.double.close()
    }
}

/// A knowledge base jobs are done for, and all that was sent it.
pub struct Rig {
    pub kb: KbDid,
    /// Shared, as it is among the tasks of a worker.
    pub client: Arc<XynologClient>,
    pub transport: FaultyTransport,
    pub content: InMemoryContent,
    texts: Arc<Mutex<VecDeque<Answered>>>,
    taking: Arc<Mutex<BTreeMap<String, Taking>>>,
    parties: Arc<Parties>,
}

/// A frame of `payload` on `channel`, the request `correlation_id` names
/// where it is one.
fn frame(channel: &str, payload: Value, correlation_id: Option<&str>) -> Frame {
    let Value::Object(payload) = payload else {
        panic!("a payload is an object")
    };
    Frame {
        bus_frame: BusFrame {
            channel: channel.to_owned(),
            payload,
            correlation_id: correlation_id.map(str::to_owned),
            scope: None,
        },
        trace: None,
        stream_id: None,
    }
}

/// The frame that tells a worker its job is cancelled.
fn cancellation() -> Frame {
    frame("job:cancel-requested", json!({ "jobId": JOB }), None)
}

/// A job `id` of `job_type`, as a claim hands it over, that states `params`,
/// and of which the record says `metadata`.
pub fn job(id: &str, job_type: &str, params: Value, metadata: Value) -> Value {
    let mut job = json!({
        "status": "running",
        "metadata": {
            "id": id,
            "type": job_type,
            "userId": "did:web:test.local:users:requester",
            "created": "2026-01-01T00:00:00.000Z",
            "retryCount": 0,
            "revision": 1,
            "maxRetries": 1,
        },
        "params": { "resourceId": SOURCE },
        "startedAt": "2026-01-01T00:00:01.000Z",
        "progress": {},
    });
    for (part, more) in [("metadata", metadata), ("params", params)] {
        let Value::Object(more) = more else {
            panic!("{part} is an object")
        };
        job[part].as_object_mut().expect("an object").extend(more);
    }
    job
}

impl Rig {
    /// One whose stream names what a job awaits.
    pub fn for_a_job() -> Rig {
        let awaited: Vec<&str> = JOB_CLAIM_CHANNELS
            .into_iter()
            .chain(JOB_COMMIT_CHANNELS)
            .chain(reply_channels_for(&[
                "browse:resource-requested",
                "browse:annotation-requested",
            ]))
            .collect();
        Rig::naming(&awaited)
    }

    /// One whose stream names `channels`.
    pub fn naming(channels: &[&str]) -> Rig {
        let parties = Arc::new(Parties::default());
        let playing = parties.clone();
        let transport = FaultyTransport::answering(
            channels,
            vec![FaultAction::Delay(A_MOMENT)],
            move |operation, payload| {
                let resource_id = payload.get("resourceId").and_then(Value::as_str);
                match (operation, resource_id) {
                    ("job:claim", _) => Ok(playing.handed(payload)),
                    ("browse:resource-requested", Some(id)) => Ok(Some(json!({
                        "resource": playing.descriptors.lock().expect("the resources")[id],
                        "lastSequence": 1,
                    }))),
                    ("browse:annotation-requested", _) => {
                        let held = GetAnnotationResponse {
                            annotation: playing.annotation(payload).expect("it is held"),
                            resource: None,
                            resolved_resource: None,
                        };
                        Ok(Some(serde_json::to_value(held).expect("an answer")))
                    }
                    ("mark:commit", Some(id)) => {
                        let batch = payload["annotations"].as_array().expect("a batch").clone();
                        let ids: Vec<Value> = batch
                            .iter()
                            .map(|annotation| annotation["id"].clone())
                            .collect();
                        playing
                            .commits
                            .lock()
                            .expect("the record")
                            .push((id.to_owned(), batch));
                        Ok(Some(
                            json!({ "persisted": ids.len(), "annotationIds": ids }),
                        ))
                    }
                    _ => Err(format!("nothing is scripted to answer {operation}")),
                }
            },
        );
        let (playing, wire) = (parties.clone(), transport.clone());
        transport.refuse_when(move |operation, payload| match operation {
            "job:claim" => {
                let refused = playing.claims_refused.lock().expect("the refusal").clone();
                let pending = playing.for_claim(payload).is_some();
                refused.or_else(|| {
                    (!pending).then(
                        || json!({ "code": "none-pending", "message": "No pending job matches" }),
                    )
                })
            }
            "browse:resource-requested" => {
                let id = payload["resourceId"].as_str().expect("a resource");
                let described = playing
                    .descriptors
                    .lock()
                    .expect("the resources")
                    .contains_key(id);
                (!described).then(|| {
                    json!({ "code": "not-found", "message": format!("Resource not found: {id}") })
                })
            }
            "browse:annotation-requested" => playing.annotation(payload).is_none().then(|| {
                json!({
                    "code": "not-found",
                    "message": archivist_messages_refusals_annotation_not_found(),
                })
            }),
            "mark:commit" => {
                if *playing.cancelling.lock().expect("the switch") {
                    wire.deliver(cancellation());
                }
                playing
                    .commit_refusals
                    .lock()
                    .expect("the refusals")
                    .pop_front()
                    .flatten()
            }
            _ => None,
        });
        let content = InMemoryContent::default();
        let texts = Arc::default();
        let taking = Arc::default();
        let client = Arc::new(XynologClient::new(
            Arc::new(Gateway {
                double: transport.clone(),
                taking: Arc::clone(&taking),
            }),
            Arc::new(Content {
                held: content.clone(),
                texts: Arc::clone(&texts),
            }),
            None,
            ClientOptions {
                timing: ClientTiming::default(),
                cache_persistence: None,
            },
        ));
        Rig {
            kb: KbDid::new("did:web:test.local").expect("a knowledge base's DID"),
            client,
            transport,
            content,
            texts,
            taking,
            parties,
        }
    }

    /// One with a resource of `text`.
    pub fn of(text: &str) -> Rig {
        let rig = Rig::for_a_job();
        rig.text("text/markdown", text);
        rig
    }

    /// One with a PDF the Smelter answers `answer` of.
    pub fn of_pdf(answer: Value) -> Rig {
        let rig = Rig::for_a_job();
        rig.describe(&[json!({ "rel": "display", "mediaType": "application/pdf" })]);
        let answer: AnchoredTextAnswer = serde_json::from_value(answer).expect("an answer");
        rig.content.seed_anchored_text(&source(), answer);
        rig
    }

    /// The gateway answers the next asks for a PDF's text with `answers`, in
    /// order, and those after them as it is seeded.
    pub fn answer_texts(&self, answers: Vec<Answered>) {
        self.texts.lock().expect("the answers").extend(answers);
    }

    /// Give the record and the gateway the resource, of `text`.
    pub fn text(&self, media_type: &str, text: &str) {
        self.describe(&[json!({ "rel": "display", "mediaType": media_type })]);
        self.content.seed(
            &source(),
            ResourceRepresentation {
                data: Binary(text.as_bytes().to_vec().into()),
                content_type: media_type.to_owned(),
            },
        );
    }

    /// Give the record the resource, in these `representations`.
    pub fn describe(&self, representations: &[Value]) {
        self.parties
            .descriptors
            .lock()
            .expect("the resources")
            .insert(
                SOURCE.to_owned(),
                json!({
                    "@context": "https://schema.org",
                    "@id": SOURCE,
                    "name": "A resource",
                    "representations": representations,
                }),
            );
    }

    /// Give the record the annotation `id` of the resource `resource_id`,
    /// whose target is `target`.
    pub fn annotate(&self, resource_id: &str, id: &str, target: Value) {
        let annotation = serde_json::from_value(json!({
            "@context": "http://www.w3.org/ns/anno.jsonld", "type": "Annotation", "id": id,
            "motivation": "highlighting", "target": target,
            "created": "2026-01-01T00:00:00.000Z",
        }))
        .expect("an annotation");
        let mut held = self.parties.annotations.lock().expect("the annotations");
        held.insert((resource_id.to_owned(), id.to_owned()), annotation);
    }

    /// The record takes the next `taken` batches, refuses the one after, and
    /// takes those that follow.
    pub fn refuse_a_commit_after(&self, taken: usize, message: &str) {
        let mut refusals = self.parties.commit_refusals.lock().expect("the refusals");
        refusals.extend((0..taken).map(|_| None));
        refusals.push_back(Some(json!({ "message": message })));
    }

    /// The record refuses the next batch, and takes those after it.
    pub fn refuse_a_commit(&self, message: &str) {
        self.refuse_a_commit_after(0, message);
    }

    /// The gateway takes nothing sent on `channel` until what this answers is
    /// told that it does.
    pub fn hold(&self, channel: &str) -> watch::Sender<bool> {
        let (take, taken) = watch::channel(false);
        self.take(channel, Taking::Held(taken));
        take
    }

    /// The gateway takes nothing sent on `channel`, and answers `refusal`.
    pub fn refuse(&self, channel: &str, refusal: TransportError) {
        self.take(channel, Taking::Refused(refusal));
    }

    fn take(&self, channel: &str, taking: Taking) {
        let mut every = self.taking.lock().expect("the gate");
        every.insert(channel.to_owned(), taking);
    }

    /// A cancellation arrives while each batch from now on is with the record.
    pub fn cancel_as_it_commits(&self) {
        *self.parties.cancelling.lock().expect("the switch") = true;
    }

    /// What has a cancellation of the job arrive.
    pub fn canceller(&self) -> impl Fn() + Send + Sync + 'static {
        let transport = self.transport.clone();
        move || transport.deliver(cancellation())
    }

    /// The dispatcher has `job`, for the next claim that accepts it.
    pub fn queue(&self, job: Value) {
        self.queued(job, false);
    }

    /// The dispatcher hands `job` to the next claim, whatever it accepts.
    pub fn queue_for_whoever_claims(&self, job: Value) {
        self.queued(job, true);
    }

    fn queued(&self, job: Value, whatever: bool) {
        let mut queue = self.parties.queue.lock().expect("the queue");
        queue.push_back(Queued { job, whatever });
    }

    /// The dispatcher announces `job` to every worker.
    pub fn announce(&self, job: &Value) {
        let announced = json!({
            "jobId": job["metadata"]["id"],
            "jobType": job["metadata"]["type"],
            "resourceId": job["params"]["resourceId"],
            "userId": job["metadata"]["userId"],
            "params": job["params"],
        });
        self.deliver("job:queued", announced, None);
    }

    /// Every claim from now on is refused with `refusal`, or none is.
    pub fn refuse_claims(&self, refusal: Option<Value>) {
        *self.parties.claims_refused.lock().expect("the refusal") = refusal;
    }

    /// `payload` arrives on `channel`, as the request `correlation_id` names
    /// where it is one.
    pub fn deliver(&self, channel: &str, payload: Value, correlation_id: Option<&str>) {
        self.transport
            .deliver(frame(channel, payload, correlation_id));
    }

    /// The job of `job_type` that states `params`, and of which the record
    /// says `metadata`, handed over by a real claim, and the claiming it is
    /// held by.
    pub async fn handed_over(
        &self,
        job_type: &str,
        params: Value,
        metadata: Value,
    ) -> (Claims, HeldJob) {
        self.queue(job(JOB, job_type, params, metadata));
        let everything = serde_json::from_value(json!([
            { "jobType": "yield" },
            { "jobType": "mark", "params": { "motivation": "highlighting" } },
            { "jobType": "mark", "params": { "motivation": "commenting" } },
            { "jobType": "mark", "params": { "motivation": "assessing" } },
            { "jobType": "mark", "params": { "motivation": "linking" } },
            { "jobType": "mark", "params": { "motivation": "tagging" } },
        ]))
        .expect("the filters of every job");
        let claims = self.client.job.claim(ClaimOptions::new(everything));
        match claims.next().await {
            Some(Ok(held)) => (claims, held),
            Some(Err(refusal)) => panic!("the claim was refused: {refusal:?}"),
            None => panic!("the claiming ended"),
        }
    }

    /// A cancellation of the job arrives, and is read.
    pub async fn cancelled(&self, mut told: watch::Receiver<bool>) {
        self.transport.deliver(cancellation());
        told.wait_for(|cancelled| *cancelled)
            .await
            .expect("the cancellation is told");
    }

    /// What the job sent on `channel`, in order.
    pub fn sent(&self, channel: &str) -> Vec<Value> {
        self.transport
            .emitted()
            .into_iter()
            .filter(|frame| frame.bus_frame.channel == channel)
            .map(|frame| Value::Object(frame.bus_frame.payload))
            .collect()
    }

    /// What each message the job sent on `channel` says it was done with, in
    /// order: null of one that does not say.
    pub fn instruments(&self, channel: &str) -> Vec<Value> {
        self.sent(channel)
            .iter()
            .map(|said| said["instrument"].clone())
            .collect()
    }

    /// Each report the job made.
    pub fn reports(&self) -> Vec<Value> {
        self.sent("job:report-progress")
            .into_iter()
            .map(|said| said["progress"].clone())
            .collect()
    }

    /// The code of each report's message.
    pub fn codes(&self) -> Vec<String> {
        self.reports()
            .iter()
            .map(|said| said["message"]["code"].as_str().expect("a code").to_owned())
            .collect()
    }

    /// Each batch the record took, with the resource it was committed on.
    pub fn commits(&self) -> Vec<(String, Vec<Value>)> {
        self.parties.commits.lock().expect("the record").clone()
    }
}

/// A job's work is done in a task of its own, which any thread may carry on.
pub fn sent_between_threads<Work: Future + Send>(work: Work) -> Work {
    work
}

pub fn source() -> ResourceId {
    as_id(SOURCE)
}

// ── what is expected, as the wire carries it ────────────────────────────

/// A report: its percentage, its message, and what else it states.
pub fn report(percentage: u64, message: Value, extra: Value) -> Value {
    let mut said = json!({ "percentage": percentage, "message": message });
    let Value::Object(extra) = extra else {
        panic!("what else a report states is an object")
    };
    said.as_object_mut().expect("an object").extend(extra);
    said
}

/// Holds that `annotation` says neither who made it, nor with what, nor that
/// it was changed (D11).
pub fn says_nothing_of_its_making(annotation: &Value) {
    for unsaid in [
        "creator",
        "generator",
        "wasAttributedTo",
        "instrument",
        "modified",
    ] {
        assert!(
            annotation.get(unsaid).is_none(),
            "an annotation says `{unsaid}`: {annotation}"
        );
    }
}

/// The selector of `kind` an annotation's target has.
pub fn selector<'a>(annotation: &'a Value, kind: &str) -> Option<&'a Value> {
    annotation["target"]["selector"]
        .as_array()
        .expect("selectors")
        .iter()
        .find(|selector| selector["type"] == kind)
}

/// The words an annotation quotes.
pub fn quoted(annotation: &Value) -> &str {
    selector(annotation, "TextQuoteSelector").expect("a quote")["exact"]
        .as_str()
        .expect("words")
}

/// The offsets an annotation of a text is at.
pub fn position(annotation: &Value) -> (u64, u64) {
    let at = selector(annotation, "TextPositionSelector").expect("a position");
    (
        at["start"].as_u64().expect("a start"),
        at["end"].as_u64().expect("an end"),
    )
}
