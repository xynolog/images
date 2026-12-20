//! What the tests of a job share: a real client over the SDK's doubles, and
//! a job handed over by a real claim.
//!
//! The test plays the dispatcher and the record by what it gives the rig,
//! and the gateway by what it seeds: a resource's bytes, and the Smelter's
//! text of a PDF. It reads back everything the job sent. The transport's
//! stream names the channels a job awaits and no others, so a request whose
//! reply they could not carry is refused where it is made.
//!
//! The gateway takes a millisecond over each reply, which is what lets a
//! cancellation arrive, and be read, while one is awaited.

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
use xynolog::prelude::JobNamespace;
use xynolog::testing::{FaultAction, FaultyTransport, InMemoryContent, as_id};
use xynolog::transport::{
    BoxFuture, ContentTransport, FailureListener, Failures, Frame, Frames, PendingReply,
    ResourceHold, Transport, Upload,
};
use xynolog::types::{
    Agent, AnchoredTextAnswer, Binary, BusFrame, ClaimOptions, ConnectionState, Envelope,
    GetAnnotationsResponse, GetResourceResponse, InferenceLimits, KbDid, PutBinaryRequest,
    ResourceId, ResourceRepresentation, ResourceRepresentationStream,
};
use xynolog_inference::client::Limits;

/// The resource the jobs here are about.
pub const SOURCE: &str = "res-source";

/// The job a test hands over.
pub const JOB: &str = "job-1";

/// How long the gateway takes over a reply, and a model over an answer.
pub const A_MOMENT: Duration = Duration::from_millis(1);

pub fn generator() -> Agent {
    serde_json::from_value(json!({
        "@type": "Software",
        "@id": "did:web:test.local:agents:xynolog-worker",
        "provider": "test",
        "model": "test",
    }))
    .expect("an agent")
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

#[derive(Default)]
struct Parties {
    queue: Mutex<VecDeque<Value>>,
    descriptors: Mutex<BTreeMap<String, Value>>,
    /// Every batch the record took: the resource, and its annotations.
    commits: Mutex<Vec<(String, Vec<Value>)>>,
    /// What the record refuses the next batches with: none, for one it takes.
    commit_refusals: Mutex<VecDeque<Option<Value>>>,
    /// Whether a cancellation arrives as each batch is with the record.
    cancelling: Mutex<bool>,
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
    fn put_binary(&self, request: PutBinaryRequest) -> Upload {
        self.held.put_binary(request)
    }

    fn get_binary<'a>(
        &'a self,
        resource_id: &'a ResourceId,
    ) -> BoxFuture<'a, Result<ResourceRepresentation, TransportError>> {
        self.held.get_binary(resource_id)
    }

    fn get_binary_stream<'a>(
        &'a self,
        resource_id: &'a ResourceId,
    ) -> BoxFuture<'a, Result<ResourceRepresentationStream, TransportError>> {
        self.held.get_binary_stream(resource_id)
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

/// A knowledge base a job is done for, and all the job sent it.
pub struct Rig {
    pub kb: KbDid,
    pub client: XynologClient,
    pub transport: FaultyTransport,
    pub content: InMemoryContent,
    texts: Arc<Mutex<VecDeque<Answered>>>,
    taking: Arc<Mutex<BTreeMap<String, Taking>>>,
    parties: Arc<Parties>,
}

/// The frame that tells a worker its job is cancelled.
fn cancellation() -> Frame {
    let Value::Object(payload) = json!({ "jobId": JOB }) else {
        unreachable!("an object")
    };
    Frame {
        bus_frame: BusFrame {
            channel: "job:cancel-requested".to_owned(),
            payload,
            correlation_id: None,
            scope: None,
        },
        trace: None,
        stream_id: None,
    }
}

impl Rig {
    pub fn new() -> Rig {
        let parties = Arc::new(Parties::default());
        let channels: Vec<&str> = JOB_CLAIM_CHANNELS
            .into_iter()
            .chain(JOB_COMMIT_CHANNELS)
            .chain(reply_channels_for(&["browse:resource-requested"]))
            .collect();
        let playing = parties.clone();
        let transport = FaultyTransport::answering(
            &channels,
            vec![FaultAction::Delay(A_MOMENT)],
            move |operation, payload| {
                let resource_id = payload.get("resourceId").and_then(Value::as_str);
                match (operation, resource_id) {
                    ("job:claim", _) => Ok(playing.queue.lock().expect("the queue").pop_front()),
                    ("browse:resource-requested", Some(id)) => Ok(Some(json!({
                        "resource": playing.descriptors.lock().expect("the resources")[id],
                        "lastSequence": 1,
                    }))),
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
            "job:claim" if playing.queue.lock().expect("the queue").is_empty() => {
                Some(json!({ "code": "none-pending", "message": "No pending job matches" }))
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
        let client = XynologClient::new(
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
        );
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
        let rig = Rig::new();
        rig.text("text/markdown", text);
        rig
    }

    /// One with a PDF the Smelter answers `answer` of.
    pub fn of_pdf(answer: Value) -> Rig {
        let rig = Rig::new();
        rig.describe(&[json!({ "mediaType": "application/pdf" })]);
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
        self.describe(&[json!({ "mediaType": media_type })]);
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

    /// A job of `job_type` that states `params`, and of which the record says
    /// `metadata`, handed over by a real claim, and the claiming it is held
    /// by.
    pub async fn handed_over(
        &self,
        job_type: &str,
        params: Value,
        metadata: Value,
    ) -> (Claims, HeldJob) {
        let mut job = json!({
            "status": "running",
            "metadata": {
                "id": JOB,
                "type": job_type,
                "userId": "did:web:test.local:users:requester",
                "created": "2026-01-01T00:00:00.000Z",
                "retryCount": 0,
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
        self.parties.queue.lock().expect("the queue").push_back(job);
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
