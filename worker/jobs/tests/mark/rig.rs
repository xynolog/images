//! What the tests of a `mark` job share: a real client over the SDK's
//! doubles, a job handed over by a real claim, and a model that answers as a
//! test scripts it.
//!
//! The test plays the dispatcher and the record by what it gives the rig,
//! and the gateway by what it seeds: a resource's bytes, and the Smelter's
//! text of a PDF. It reads back everything the job sent. The transport's
//! stream names the channels a mark job awaits and no others, so a request
//! whose reply they could not carry is refused where it is made.
//!
//! The clock is Tokio's, paused. The gateway takes a millisecond over each
//! reply, and the model over each answer, which is what lets a cancellation
//! arrive, and be read, while either is awaited.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::time::{sleep, timeout};
use xynolog::bus::reply_channels_for;
use xynolog::claims::{Claims, HeldJob, HeldMarkJob, JOB_CLAIM_CHANNELS, JOB_COMMIT_CHANNELS};
use xynolog::client::{ClientTiming, XynologClient};
use xynolog::prelude::JobNamespace;
use xynolog::testing::{
    FaultAction, FaultyTransport, InMemoryContent, TestClientOptions, as_id, create_test_client,
};
use xynolog::text_offsets::Offsets;
use xynolog::transport::Frame;
use xynolog::types::{
    Agent, AnchoredTextAnswer, Binary, BusFrame, ClaimOptions, InferenceLimits, InferenceProvider,
    JobFilter, KbDid, MarkJobResult, ResourceId, ResourceRepresentation,
};
use xynolog_inference::client::{
    InferenceClient, InferenceResponse, Limits, StructuredResponse, TokenUsage,
};
use xynolog_inference::error::InferenceError;
use xynolog_text::{Chunking, Cut, cut_chunk, estimate_tokens};
use xynolog_worker_jobs::answer_formats::AnswerFormat;
use xynolog_worker_jobs::chunk_plan::{DetectionBudget, derive_detection_budget};
use xynolog_worker_jobs::failure::WorkError;
use xynolog_worker_jobs::mark::mark;
use xynolog_worker_jobs::work::{AtWork, Ended, Stood};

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

// ── the model ───────────────────────────────────────────────────────────

/// A generation a model was asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub prompt: String,
    pub max_tokens: u64,
    pub temperature: f64,
    pub element: Map<String, Value>,
}

type Items = Box<dyn Fn(usize, &str) -> Vec<Value> + Send + Sync>;
type Counts = Box<dyn Fn(usize) -> Result<StructuredResponse, InferenceError> + Send + Sync>;

/// A model that answers each call for items, and each count where it is
/// given counts, as its test scripts them. Which call of its kind one is,
/// from 0, is what a script answers by. A count is told from a call for
/// items by the element it asks for.
pub struct Model {
    pub window: Limits,
    pub max_concurrency: usize,
    /// How long it takes over each answer.
    pub takes: Duration,
    pub stop_reason: &'static str,
    /// What it counts each answer at, in tokens, where it counts.
    pub output_tokens: Option<u64>,
    items: Items,
    counts: Option<Counts>,
    asked: Mutex<Vec<Asked>>,
    counted: Mutex<Vec<Asked>>,
    in_flight: AtomicUsize,
    most_in_flight: AtomicUsize,
    unanswered: AtomicUsize,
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

/// A model's answer to a count: its one element.
pub fn count_of(count: u64) -> Result<StructuredResponse, InferenceError> {
    Ok(StructuredResponse {
        items: vec![json!({ "count": count })],
        stop_reason: "end_turn".to_owned(),
        usage: None,
    })
}

impl Model {
    /// A model with room for any text here in one piece, which answers the
    /// nth call for items, over its prompt, with what `items` says.
    pub fn answering(items: impl Fn(usize, &str) -> Vec<Value> + Send + Sync + 'static) -> Model {
        Model {
            window: window(8192),
            max_concurrency: 1,
            takes: A_MOMENT,
            stop_reason: "end_turn",
            output_tokens: None,
            items: Box::new(items),
            counts: None,
            asked: Mutex::new(Vec::new()),
            counted: Mutex::new(Vec::new()),
            in_flight: AtomicUsize::new(0),
            most_in_flight: AtomicUsize::new(0),
            unanswered: AtomicUsize::new(0),
        }
    }

    /// A model that answers each call for items with the next of `replies`,
    /// and any beyond them with the last.
    pub fn saying(replies: Vec<Vec<Value>>) -> Model {
        Model::answering(move |nth, _| replies[nth.min(replies.len() - 1)].clone())
    }

    /// A model that finds nothing.
    pub fn finding_nothing() -> Model {
        Model::saying(vec![vec![]])
    }

    /// One that checks its yield, and answers the nth count with what
    /// `counts` says.
    pub fn counting(
        self,
        counts: impl Fn(usize) -> Result<StructuredResponse, InferenceError> + Send + Sync + 'static,
    ) -> Model {
        Model {
            counts: Some(Box::new(counts)),
            ..self
        }
    }

    /// The model with `change` made to how it answers.
    pub fn with(mut self, change: impl FnOnce(&mut Model)) -> Model {
        change(&mut self);
        self
    }

    /// The calls for items made so far, in order.
    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().expect("the calls").clone()
    }

    pub fn prompts(&self) -> Vec<String> {
        self.asked().into_iter().map(|call| call.prompt).collect()
    }

    /// The counts asked for so far, in order.
    pub fn counted(&self) -> Vec<Asked> {
        self.counted.lock().expect("the counts").clone()
    }

    /// How many calls for items were with it at once, at the most.
    pub fn most_in_flight(&self) -> usize {
        self.most_in_flight.load(Ordering::SeqCst)
    }

    /// How many calls for items were ended before it answered them.
    pub fn unanswered(&self) -> usize {
        self.unanswered.load(Ordering::SeqCst)
    }
}

/// A call for items that is with the model: ended without an answer, it is
/// counted as one.
struct InFlight<'a>(&'a Model, bool);

impl<'a> InFlight<'a> {
    fn begun(model: &'a Model) -> InFlight<'a> {
        let now = model.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        model.most_in_flight.fetch_max(now, Ordering::SeqCst);
        InFlight(model, false)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
        if !self.1 {
            self.0.unanswered.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl InferenceClient for Model {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        "stand-in"
    }

    fn max_concurrency(&self) -> usize {
        self.max_concurrency
    }

    fn verify_detection_yield(&self) -> bool {
        self.counts.is_some()
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        Ok(self.window.clone())
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        panic!("a mark job asks its model for no text")
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        let call = Asked {
            prompt: prompt.to_owned(),
            max_tokens,
            temperature,
            element: element.clone(),
        };
        if element == AnswerFormat::Count.element() {
            let counts = self.counts.as_ref().expect("no count is asked of it");
            let nth = {
                let mut counted = self.counted.lock().expect("the counts");
                counted.push(call);
                counted.len() - 1
            };
            return counts(nth);
        }
        let nth = {
            let mut asked = self.asked.lock().expect("the calls");
            asked.push(call);
            asked.len() - 1
        };
        let mut in_flight = InFlight::begun(self);
        let items = (self.items)(nth, prompt);
        sleep(self.takes).await;
        in_flight.1 = true;
        Ok(StructuredResponse {
            items,
            stop_reason: self.stop_reason.to_owned(),
            usage: self.output_tokens.map(|output_tokens| TokenUsage {
                input_tokens: 1,
                output_tokens,
            }),
        })
    }
}

// ── the pieces a job is to ask about ────────────────────────────────────

/// The pieces of `text` a unit's walk cuts from `at`, at one size
/// throughout, each with the offset it was cut from: the size holds from
/// piece to piece where the provider counts no tokens.
pub fn cuts_of(text: &str, budget: &DetectionBudget, at: u64, size: u64) -> Vec<(u64, Cut)> {
    let chunking = Chunking::new(size, budget.overlap).expect("a chunking");
    let (mut at, end) = (at as usize, Offsets::of(text).len());
    let mut cuts = Vec::new();
    while at < end {
        let cut = cut_chunk(text, at, &chunking).expect("a piece");
        let next = cut.next;
        cuts.push((at as u64, cut));
        at = next;
    }
    cuts
}

/// A window that leaves `room` tokens beside a prompt whose words around a
/// piece are `scaffold`: a third of the room is a piece.
pub fn room_beside(scaffold: &str, room: u64) -> Limits {
    window(estimate_tokens(scaffold) as u64 + room)
}

/// The budget of a unit whose prompt has `scaffold` around each piece.
pub fn budget_of(limits: &Limits, scaffold: &str) -> DetectionBudget {
    derive_detection_budget(limits, estimate_tokens(scaffold), 1).expect("a budget")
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

/// A knowledge base a job is done for, and all the job sent it.
pub struct Rig {
    pub kb: KbDid,
    pub client: Arc<XynologClient>,
    pub transport: FaultyTransport,
    pub content: InMemoryContent,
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

/// How a job a test ran ended, and where it stood.
pub struct Ran {
    pub ended: Result<Ended<MarkJobResult>, WorkError>,
    /// The finished units and the cursors a failure would carry.
    pub stood: Value,
}

impl Ran {
    /// The job's result, as the wire carries it.
    pub fn result(&self) -> Value {
        match &self.ended {
            Ok(Ended::Completed(result)) => serde_json::to_value(result).expect("a result"),
            Ok(Ended::Cancelled(units)) => panic!("the job was cancelled: {units:?}"),
            Err(failure) => panic!("the job failed: {}", failure.words()),
        }
    }

    /// The units a cancelled job had finished.
    pub fn cancelled(&self) -> &[String] {
        match &self.ended {
            Ok(Ended::Cancelled(units)) => units,
            Ok(Ended::Completed(result)) => panic!("the job completed: {result:?}"),
            Err(failure) => panic!("the job failed: {}", failure.words()),
        }
    }

    pub fn failure(&self) -> &WorkError {
        match &self.ended {
            Err(failure) => failure,
            Ok(_) => panic!("the job did not fail"),
        }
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
        let made = create_test_client(TestClientOptions {
            transport: Some(transport.clone()),
            ..TestClientOptions::new(ClientTiming::default())
        });
        Rig {
            kb: KbDid::new("did:web:test.local").expect("a knowledge base's DID"),
            client: made.client,
            transport,
            content: made.content,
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

    /// A cancellation arrives while each batch from now on is with the record.
    pub fn cancel_as_it_commits(&self) {
        *self.parties.cancelling.lock().expect("the switch") = true;
    }

    /// What has a cancellation of the job arrive.
    pub fn canceller(&self) -> impl Fn() + Send + Sync + 'static {
        let transport = self.transport.clone();
        move || transport.deliver(cancellation())
    }

    /// The job, handed over by a real claim, and the claiming it is held by.
    pub async fn claimed(&self, params: Value, metadata: Value) -> (Claims, HeldMarkJob) {
        let mut job = json!({
            "status": "running",
            "metadata": {
                "id": JOB,
                "type": "mark",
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
        let everything: Vec<JobFilter> = [
            "highlighting",
            "commenting",
            "assessing",
            "linking",
            "tagging",
        ]
        .into_iter()
        .map(|motivation| json!({ "jobType": "mark", "params": { "motivation": motivation } }))
        .map(|filter| serde_json::from_value(filter).expect("a filter"))
        .collect();
        let claims = self.client.job.claim(ClaimOptions::new(everything));
        match claims.next().await {
            Some(Ok(HeldJob::Mark(job))) => (claims, job),
            Some(Ok(HeldJob::Yield(_))) => panic!("a yield job was handed over"),
            Some(Err(refusal)) => panic!("the claim was refused: {refusal:?}"),
            None => panic!("the claiming ended"),
        }
    }

    /// Do a first attempt of a job of these `params`.
    pub async fn ran(&self, params: Value, model: &Model) -> Ran {
        self.resumed(params, json!({}), model).await
    }

    /// Do a job its record says `metadata` of: the units earlier attempts
    /// finished, and the cursors they left.
    pub async fn resumed(&self, params: Value, metadata: Value, model: &Model) -> Ran {
        let (_claims, held) = self.claimed(params, metadata).await;
        self.done(&held, model).await
    }

    /// Do a job that was cancelled between its claim and its work.
    pub async fn cancelled_at_once(&self, params: Value, model: &Model) -> Ran {
        let (_claims, held) = self.claimed(params, json!({})).await;
        self.transport.deliver(cancellation());
        let mut cancelled = held.cancelled();
        cancelled
            .wait_for(|cancelled| *cancelled)
            .await
            .expect("the cancellation is told");
        self.done(&held, model).await
    }

    async fn done(&self, held: &HeldMarkJob, model: &Model) -> Ran {
        let generator = generator();
        let at = AtWork {
            client: &self.client,
            kb: &self.kb,
            model,
            generator: &generator,
        };
        let stood = Stood::of(held.record());
        let ended = sent_between_threads(mark(&at, held, &stood)).await;
        Ran {
            ended,
            stood: serde_json::to_value(stood.reached()).expect("where the job stood"),
        }
    }

    /// Do a job, and give it up after `bound`. Answers where it then stood.
    pub async fn given_up_after(&self, bound: Duration, params: Value, model: &Model) -> Value {
        let (_claims, held) = self.claimed(params, json!({})).await;
        let generator = generator();
        let at = AtWork {
            client: &self.client,
            kb: &self.kb,
            model,
            generator: &generator,
        };
        let stood = Stood::of(held.record());
        timeout(bound, mark(&at, &held, &stood))
            .await
            .expect_err("the job was not done by then");
        serde_json::to_value(stood.reached()).expect("where the job stood")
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

    /// The batches the record took.
    pub fn batches(&self) -> Vec<Vec<Value>> {
        let commits = self.parties.commits.lock().expect("the record");
        assert!(commits.iter().all(|(resource, _)| resource == SOURCE));
        commits.iter().map(|(_, batch)| batch.clone()).collect()
    }

    /// Every annotation the record took, in order.
    pub fn committed(&self) -> Vec<Value> {
        self.batches().into_iter().flatten().collect()
    }

    /// Each checkpoint: the units finished, and the units' cursors.
    pub fn checkpoints(&self) -> Vec<(Value, Value)> {
        self.sent("job:checkpoint")
            .into_iter()
            .map(|said| (said["completedUnits"].clone(), said["unitCursors"].clone()))
            .collect()
    }
}

/// A job's work is done in a task of its own, which any thread may carry on.
fn sent_between_threads<Work: Future + Send>(work: Work) -> Work {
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

pub fn cursor(next: u64, size: u64, found: u64, emitted: u64, errors: u64) -> Value {
    json!({ "next": next, "size": size, "found": found, "emitted": emitted, "errors": errors })
}

/// A body of plain text, with its language where it states one.
pub fn textual(value: &str, purpose: &str, language: Option<&str>) -> Value {
    let mut body = json!({
        "type": "TextualBody", "value": value, "purpose": purpose, "format": "text/plain",
    });
    if let Some(language) = language {
        body["language"] = json!(language);
    }
    body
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

/// The words of each annotation of each batch.
pub fn words_of(batches: &[Vec<Value>]) -> Vec<Vec<&str>> {
    batches
        .iter()
        .map(|batch| batch.iter().map(quoted).collect())
        .collect()
}
