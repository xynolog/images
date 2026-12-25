//! The limits report, as a service gives it to the bus's requests for its
//! models' limits.
//!
//! A report never fails and never waits on a provider: a discovery that
//! fails, and one that has not answered within Protocol's bound, each
//! leave that engine out, and the engines that answered are still reported.
//! An engine left out is asked about again at the next report.
//!
//! A request for the limits is answered with a report: once, on its
//! operation's result channel, with the request's correlation id, in the
//! trace the request was sent under. No request waits for another's report.
//!
//! What is left out, and what could not be sent, is said in the log, in the
//! lines of Protocol's `worker/messages`.
//!
//! The clients here are this file's own, as a service's tests write theirs:
//! what a driver learns of its provider is held by the driver's own tests.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use xynolog::bus::{Bus, LIMITS_OPERATIONS};
use xynolog::channels::{
    Channel, GatherLimitsRequested, JobLimitsRequested, MatchLimitsRequested, Request, Unscoped,
};
use xynolog::errors::{BusRequestError, TransportError, TransportErrorCode};
use xynolog::event_bus::EventBus;
use xynolog::protocol_data::worker_messages;
use xynolog::testing::FaultyTransport;
use xynolog::timing::{ClientTiming, INFERENCE_LIMITS_TIMEOUT};
use xynolog::transport::{
    BoxFuture, FailureListener, Failures, Frame, Frames, PendingReply, ResourceHold,
    STREAM_BACKLOG, Transport,
};
use xynolog::types::{
    BusFrame, CommandError, ConnectionState, Envelope, FrameRefusal, FrameRefusalReason,
    InferenceLimits, InferenceLimitsRequest, InferenceLimitsResult, InferenceProvider, ResourceId,
    TraceCarrier,
};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{InferenceError, ProviderStatusError};
use xynolog_inference::limits_report::answer_limits_requests;
use xynolog_inference::once::Once;
use xynolog_logging::testing::{line_of, logged_by, logging};

/// How far short of the bound, and how far past it, a test moves the clock.
const MOMENT: Duration = Duration::from_millis(100);

fn locked<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().expect("no test thread panicked holding it")
}

// ── the clients ─────────────────────────────────────────────────────────

/// What a provider a test plays answers the next time it is asked for a
/// model's window.
#[derive(Debug, Clone, Copy)]
enum Show {
    Window(u64),
    Refused(u16),
    /// Nothing, until the test releases it.
    Hold,
}

/// A provider a test plays, asked for a model's window as Ollama's
/// `/api/show` is.
struct Played {
    show: Mutex<Show>,
    /// The model of each asking, in the order asked.
    shows: Mutex<Vec<String>>,
    released: Semaphore,
    holding: AtomicUsize,
}

impl Played {
    fn answering(show: Show) -> Arc<Played> {
        Arc::new(Played {
            show: Mutex::new(show),
            shows: Mutex::new(Vec::new()),
            released: Semaphore::new(0),
            holding: AtomicUsize::new(0),
        })
    }

    fn answer(&self, show: Show) {
        *locked(&self.show) = show;
    }

    /// Answer each asking that is held with `show`.
    fn release(&self, show: Show) {
        self.answer(show);
        self.released
            .add_permits(self.holding.load(Ordering::SeqCst));
    }

    fn shows(&self) -> Vec<String> {
        locked(&self.shows).clone()
    }

    async fn asked(self: Arc<Played>, model: String) -> Result<Limits, InferenceError> {
        locked(&self.shows).push(model.clone());
        let mut show = *locked(&self.show);
        if let Show::Hold = show {
            self.holding.fetch_add(1, Ordering::SeqCst);
            let permit = self.released.acquire().await;
            self.holding.fetch_sub(1, Ordering::SeqCst);
            permit
                .expect("the played provider is never closed")
                .forget();
            show = *locked(&self.show);
        }
        match show {
            Show::Window(tokens) => Ok(shared(tokens)),
            Show::Refused(status) => Err(ProviderStatusError::new(
                format!("the played provider's window of {model}: refused with status {status}"),
                status,
            )
            .into()),
            Show::Hold => unreachable!("a held asking is released with an answer"),
        }
    }
}

/// Where a client's limits come from.
enum Source {
    /// What it states, as the mock does.
    Stated(Limits),
    /// A provider a test plays, learned once for every caller as a driver
    /// learns them.
    Played(Arc<Played>, Once<Limits>),
}

/// A client written by a test, as a service's tests write theirs.
struct Client {
    provider: InferenceProvider,
    model: String,
    source: Source,
    /// The callers waiting on its limits now.
    waiting: Arc<AtomicUsize>,
}

/// One caller's wait on a client's limits, counted while it lasts.
struct Waiting(Arc<AtomicUsize>);

impl Waiting {
    fn begun(waiting: &Arc<AtomicUsize>) -> Waiting {
        waiting.fetch_add(1, Ordering::SeqCst);
        Waiting(waiting.clone())
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Client {
    fn stated(provider: InferenceProvider, model: &str, limits: Limits) -> Client {
        Client {
            provider,
            model: model.to_owned(),
            source: Source::Stated(limits),
            waiting: Arc::default(),
        }
    }

    fn played(played: &Arc<Played>, model: &str) -> Client {
        Client {
            provider: InferenceProvider::Ollama,
            model: model.to_owned(),
            source: Source::Played(played.clone(), Once::default()),
            waiting: Arc::default(),
        }
    }
}

impl InferenceClient for Client {
    fn provider(&self) -> InferenceProvider {
        self.provider
    }

    fn model_id(&self) -> &str {
        &self.model
    }

    fn max_concurrency(&self) -> usize {
        1
    }

    fn verify_detection_yield(&self) -> bool {
        true
    }

    fn sends_temperature(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        let _waiting = Waiting::begun(&self.waiting);
        match &self.source {
            Source::Stated(limits) => Ok(limits.clone()),
            Source::Played(played, learned) => {
                let played = played.clone();
                let model = self.model.clone();
                learned.get(move || played.asked(model)).await
            }
        }
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        unreachable!("a limits report asks nothing of a schema")
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        unreachable!("a limits report asks for no generation")
    }

    async fn generate_structured(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
        _element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        unreachable!("a limits report asks for no generation")
    }
}

fn limits(
    context_tokens: u64,
    max_output_tokens: u64,
    accepts_temperature: Option<bool>,
) -> Limits {
    Limits {
        wire: InferenceLimits {
            context_tokens,
            max_output_tokens,
            accepts_temperature,
        },
        output_tokens_per_hour: None,
    }
}

/// An Ollama model's limits: one window, shared by what is read and what is
/// written.
fn shared(context_tokens: u64) -> Limits {
    limits(context_tokens, context_tokens, Some(true))
}

/// The same, as the wire carries them.
fn shared_on_the_wire(context_tokens: u64) -> Value {
    json!({"contextTokens": context_tokens, "maxOutputTokens": context_tokens, "acceptsTemperature": true})
}

fn mock() -> Client {
    Client::stated(
        InferenceProvider::Ollama,
        "mock-model",
        limits(200_000, 64_000, None),
    )
}

fn mock_engine() -> Value {
    json!({
        "engine": {"provider": "ollama", "model": "mock-model"},
        "limits": {"contextTokens": 200_000, "maxOutputTokens": 64_000},
    })
}

fn reported(engines: Vec<Value>) -> Value {
    json!({"response": {"limits": engines}})
}

// ── the bus ─────────────────────────────────────────────────────────────

/// A transport whose stream names every limits request, so a request an
/// answerer does not answer still reaches it.
fn transport() -> FaultyTransport {
    FaultyTransport::new(LIMITS_OPERATIONS, Vec::new())
}

/// The requests of `R` answered with `clients` over `transport`, until the
/// task is aborted or the bus's frames end.
fn answering<R>(
    transport: Arc<dyn Transport>,
    clients: Vec<Client>,
) -> JoinHandle<Result<(), BusRequestError>>
where
    R: Request<Payload = InferenceLimitsRequest> + Unscoped + 'static,
    R::Result: Channel<Payload = InferenceLimitsResult>,
    R::Failure: Channel<Payload = CommandError>,
{
    let bus = Bus::new(transport, ClientTiming::default());
    tokio::spawn(async move { answer_limits_requests::<R, _>(&bus, &clients).await })
}

/// A request of `R`, as a transport delivers one: with what the gateway
/// stamped on it.
fn asked<R: Channel>(correlation_id: &str, trace: Option<TraceCarrier>) -> Frame {
    let mut payload = Map::new();
    payload.insert(
        "_userId".to_owned(),
        json!("did:web:test.local:users:asker"),
    );
    Frame {
        bus_frame: BusFrame {
            channel: R::NAME.to_owned(),
            payload,
            correlation_id: Some(correlation_id.to_owned()),
            scope: None,
        },
        trace,
        stream_id: None,
    }
}

/// What was sent through `transport`: each frame's channel, its correlation
/// id and its payload.
fn said(transport: &FaultyTransport) -> Vec<(String, Option<String>, Value)> {
    transport
        .emitted()
        .into_iter()
        .map(|frame| {
            (
                frame.bus_frame.channel,
                frame.bus_frame.correlation_id,
                Value::Object(frame.bus_frame.payload),
            )
        })
        .collect()
}

/// That nothing was sent through `transport`.
fn nothing_said(transport: &FaultyTransport) {
    let said = said(transport);
    assert!(said.is_empty(), "{said:?}");
}

fn answer<R: Request>(
    correlation_id: &str,
    engines: Vec<Value>,
) -> (String, Option<String>, Value) {
    (
        <R::Result as Channel>::NAME.to_owned(),
        Some(correlation_id.to_owned()),
        reported(engines),
    )
}

/// Give the tasks turns enough for what was delivered to be read and
/// answered.
async fn turns() {
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
}

/// Give the tasks turns until `holds` does, or until turns enough for it
/// have passed: what follows says what did not happen.
async fn until(holds: impl Fn() -> bool) {
    for _ in 0..1_000 {
        if holds() {
            return;
        }
        tokio::task::yield_now().await;
    }
}

/// Stop `answering`, and see that it stopped as a dropped future does.
async fn stopped(answering: JoinHandle<Result<(), BusRequestError>>) {
    answering.abort();
    let ended = answering
        .await
        .expect_err("an aborted answering does not end on its own");
    assert!(ended.is_cancelled(), "{ended}");
}

/// The report the one request of `asked` is answered with, through an
/// answering of `JobLimitsRequested` with `clients`.
async fn report(clients: Vec<Client>) -> Value {
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(Arc::new(transport.clone()), clients);
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>("request-1", None));
    until(|| !transport.emitted().is_empty()).await;
    let mut said = said(&transport);
    stopped(answering).await;
    assert_eq!(said.len(), 1, "{said:?}");
    let (_, _, payload) = said.remove(0);
    payload
}

// ── what a report says ──────────────────────────────────────────────────

#[tokio::test]
async fn a_report_leaves_the_rate_off_the_wire_and_says_a_model_takes_no_temperature() {
    // What a driver learns of a model has one member the wire does not carry: the rate, which is for the
    // worker's own budget. The rest is the SDK's InferenceLimits, sent as it is.
    let everything = Limits {
        wire: InferenceLimits {
            context_tokens: 200_000,
            max_output_tokens: 64_000,
            accepts_temperature: Some(false),
        },
        output_tokens_per_hour: Some(1_000_000),
    };
    assert_eq!(
        report(vec![Client::stated(
            InferenceProvider::Ollama,
            "mock-model",
            everything,
        )])
        .await,
        reported(vec![json!({
            "engine": {"provider": "ollama", "model": "mock-model"},
            "limits": {"contextTokens": 200_000, "maxOutputTokens": 64_000, "acceptsTemperature": false},
        })])
    );
}

#[tokio::test]
async fn what_a_driver_does_not_claim_is_left_off_the_wire() {
    // Whether a model takes a temperature may be left out: absent is no claim, and a null would be one.
    assert_eq!(report(vec![mock()]).await, reported(vec![mock_engine()]));
}

#[tokio::test]
async fn each_engine_is_reported_in_the_order_given_as_its_client_states_it() {
    let clients = vec![
        Client::stated(
            InferenceProvider::Anthropic,
            "claude-x",
            limits(200_000, 64_000, Some(false)),
        ),
        Client::stated(InferenceProvider::Ollama, "llama3", shared(4096)),
        mock(),
    ];
    assert_eq!(
        report(clients).await,
        reported(vec![
            json!({
                "engine": {"provider": "anthropic", "model": "claude-x"},
                "limits": {"contextTokens": 200_000, "maxOutputTokens": 64_000, "acceptsTemperature": false},
            }),
            json!({"engine": {"provider": "ollama", "model": "llama3"}, "limits": shared_on_the_wire(4096)}),
            mock_engine(),
        ])
    );
}

#[tokio::test]
async fn an_engine_is_reported_once_however_many_clients_hold_it() {
    let played = Played::answering(Show::Window(8192));
    let clients = ["llama3", "llama3", "gemma2", "llama3"]
        .into_iter()
        .map(|model| Client::played(&played, model))
        .collect();
    let payload = report(clients).await;
    let engines: Vec<&Value> = payload["response"]["limits"]
        .as_array()
        .expect("a report is a list")
        .iter()
        .map(|engine| &engine["engine"])
        .collect();
    assert_eq!(
        engines,
        [
            &json!({"provider": "ollama", "model": "llama3"}),
            &json!({"provider": "ollama", "model": "gemma2"}),
        ]
    );
    // The first client of an engine is the one asked.
    let mut shows = played.shows();
    shows.sort();
    assert_eq!(shows, ["gemma2", "llama3"]);
}

#[tokio::test]
async fn no_clients_are_no_engines() {
    assert_eq!(report(Vec::new()).await, reported(Vec::new()));
}

#[tokio::test]
async fn an_engine_that_cannot_be_learned_is_left_out_and_asked_about_again_at_the_next_report() {
    logging();
    let played = Played::answering(Show::Refused(500));
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(
        Arc::new(transport.clone()),
        vec![mock(), Client::played(&played, "llama3")],
    );
    turns().await;

    // The healthy engine is still reported.
    transport.deliver(asked::<JobLimitsRequested>("request-1", None));
    until(|| transport.emitted().len() == 1).await;
    played.answer(Show::Window(8192));
    transport.deliver(asked::<JobLimitsRequested>("request-2", None));
    until(|| transport.emitted().len() == 2).await;

    assert_eq!(
        said(&transport),
        [
            answer::<JobLimitsRequested>("request-1", vec![mock_engine()]),
            answer::<JobLimitsRequested>(
                "request-2",
                vec![
                    mock_engine(),
                    json!({"engine": {"provider": "ollama", "model": "llama3"}, "limits": shared_on_the_wire(8192)}),
                ]
            ),
        ]
    );
    assert_eq!(played.shows().len(), 2);
    stopped(answering).await;
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_has_not_answered_in_a_second_and_a_half_is_left_out_and_its_answer_is_kept_when_it_comes()
 {
    logging();
    let played = Played::answering(Show::Hold);
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(
        Arc::new(transport.clone()),
        vec![Client::played(&played, "llama3"), mock()],
    );
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>("request-1", None));
    until(|| played.holding.load(Ordering::SeqCst) == 1).await;
    tokio::time::advance(INFERENCE_LIMITS_TIMEOUT - MOMENT).await;
    turns().await;
    nothing_said(&transport);
    tokio::time::advance(2 * MOMENT).await;
    until(|| !transport.emitted().is_empty()).await;
    assert_eq!(
        said(&transport),
        [answer::<JobLimitsRequested>(
            "request-1",
            vec![mock_engine()]
        )]
    );

    // Nothing was thrown away by not waiting: the provider's answer, when it comes, is the next report's.
    assert_eq!(played.holding.load(Ordering::SeqCst), 1);
    played.release(Show::Window(8192));
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>("request-2", None));
    until(|| transport.emitted().len() == 2).await;
    assert_eq!(
        said(&transport)[1..],
        [answer::<JobLimitsRequested>(
            "request-2",
            vec![
                json!({"engine": {"provider": "ollama", "model": "llama3"}, "limits": shared_on_the_wire(8192)}),
                mock_engine(),
            ]
        )]
    );
    assert_eq!(played.shows().len(), 1);
    stopped(answering).await;
}

#[tokio::test]
async fn a_report_dropped_with_its_answering_stops_waiting_on_its_clients() {
    let played = Played::answering(Show::Hold);
    let client = Client::played(&played, "llama3");
    let waiting = client.waiting.clone();
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(Arc::new(transport.clone()), vec![client]);
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>("request-1", None));
    until(|| played.holding.load(Ordering::SeqCst) == 1).await;
    assert_eq!(waiting.load(Ordering::SeqCst), 1);

    stopped(answering).await;
    // The report's wait on the client is gone with it. The asking is the client's, and goes on.
    assert_eq!(waiting.load(Ordering::SeqCst), 0);
    assert_eq!(played.holding.load(Ordering::SeqCst), 1);
}

// ── answering a request ─────────────────────────────────────────────────

/// A request of `R` is answered once on `R`'s result channel with its
/// correlation id, and each request is answered.
async fn answered_once<R>()
where
    R: Request<Payload = InferenceLimitsRequest> + Unscoped + 'static,
    R::Result: Channel<Payload = InferenceLimitsResult>,
    R::Failure: Channel<Payload = CommandError>,
{
    let transport = transport();
    let answering = answering::<R>(Arc::new(transport.clone()), vec![mock()]);
    turns().await;
    // Nothing is said until something is asked.
    nothing_said(&transport);

    transport.deliver(asked::<R>("request-1", None));
    until(|| !transport.emitted().is_empty()).await;
    assert_eq!(
        said(&transport),
        [answer::<R>("request-1", vec![mock_engine()])],
        "{}",
        R::NAME
    );

    // Each request is answered, with its own correlation id.
    transport.deliver(asked::<R>("request-2", None));
    until(|| transport.emitted().len() == 2).await;
    turns().await;
    assert_eq!(
        said(&transport),
        [
            answer::<R>("request-1", vec![mock_engine()]),
            answer::<R>("request-2", vec![mock_engine()]),
        ],
        "{}",
        R::NAME
    );
    stopped(answering).await;
}

#[tokio::test]
async fn a_request_is_answered_once_on_its_operations_result_channel_with_its_correlation_id() {
    // Every limits operation the bus names is one this crate answers: an operation added there fails here.
    let answered = BTreeSet::from([
        GatherLimitsRequested::NAME,
        JobLimitsRequested::NAME,
        MatchLimitsRequested::NAME,
    ]);
    assert_eq!(
        answered,
        LIMITS_OPERATIONS.iter().copied().collect::<BTreeSet<_>>()
    );

    answered_once::<GatherLimitsRequested>().await;
    answered_once::<JobLimitsRequested>().await;
    answered_once::<MatchLimitsRequested>().await;
}

#[tokio::test]
async fn only_the_operation_named_is_answered() {
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(Arc::new(transport.clone()), vec![mock()]);
    turns().await;
    transport.deliver(asked::<GatherLimitsRequested>("another-services", None));
    turns().await;
    nothing_said(&transport);
    assert!(!answering.is_finished());
    stopped(answering).await;
}

#[tokio::test]
async fn a_request_the_bus_refused_is_answered_as_the_bus_answers_a_refusal() {
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(Arc::new(transport.clone()), vec![mock()]);
    turns().await;
    transport.deliver_refusal(FrameRefusal {
        payload: Some(json!({"_userId": "did:web:test.local:users:asker"})),
        correlation_id: Some("refused-1".to_owned()),
        ..FrameRefusal::new(
            JobLimitsRequested::NAME,
            "payload",
            FrameRefusalReason::Malformed,
        )
    });
    until(|| !transport.emitted().is_empty()).await;
    let answered: Vec<(String, Option<String>)> = said(&transport)
        .into_iter()
        .map(|(channel, correlation_id, _)| (channel, correlation_id))
        .collect();
    assert_eq!(
        answered,
        [(
            <<JobLimitsRequested as Request>::Failure as Channel>::NAME.to_owned(),
            Some("refused-1".to_owned())
        )]
    );
    stopped(answering).await;
}

#[tokio::test]
async fn an_engine_that_cannot_be_learned_is_left_out_of_the_answer_and_the_request_is_still_answered()
 {
    let played = Played::answering(Show::Refused(500));
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(
        Arc::new(transport.clone()),
        vec![Client::played(&played, "llama3"), mock()],
    );
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>("request-1", None));
    until(|| !transport.emitted().is_empty()).await;
    assert_eq!(
        said(&transport),
        [answer::<JobLimitsRequested>(
            "request-1",
            vec![mock_engine()]
        )]
    );
    stopped(answering).await;
}

#[tokio::test(start_paused = true)]
async fn no_request_waits_for_the_report_of_another() {
    let played = Played::answering(Show::Hold);
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(
        Arc::new(transport.clone()),
        vec![Client::played(&played, "llama3"), mock()],
    );
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>("request-1", None));
    transport.deliver(asked::<JobLimitsRequested>("request-2", None));
    until(|| played.holding.load(Ordering::SeqCst) == 1).await;
    tokio::time::advance(INFERENCE_LIMITS_TIMEOUT - MOMENT).await;
    turns().await;
    nothing_said(&transport);

    // Once the bound is past, both are answered: the second did not wait out the first's report and then its own.
    tokio::time::advance(2 * MOMENT).await;
    until(|| transport.emitted().len() == 2).await;
    let mut said = said(&transport);
    said.sort_by(|one, other| one.1.cmp(&other.1));
    assert_eq!(
        said,
        [
            answer::<JobLimitsRequested>("request-1", vec![mock_engine()]),
            answer::<JobLimitsRequested>("request-2", vec![mock_engine()]),
        ]
    );
    stopped(answering).await;
}

#[tokio::test]
async fn an_answer_is_sent_in_the_trace_its_request_was_sent_under() {
    let sent_under = TraceCarrier {
        traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
        tracestate: None,
    };
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(Arc::new(transport.clone()), vec![mock()]);
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>(
        "traced",
        Some(sent_under.clone()),
    ));
    until(|| transport.emitted().len() == 1).await;
    transport.deliver(asked::<JobLimitsRequested>("untraced", None));
    until(|| transport.emitted().len() == 2).await;

    let sent: Vec<(Option<String>, Option<TraceCarrier>)> = transport
        .emitted()
        .into_iter()
        .map(|frame| (frame.bus_frame.correlation_id, frame.trace))
        .collect();
    assert_eq!(
        sent,
        [
            (Some("traced".to_owned()), Some(sent_under)),
            (Some("untraced".to_owned()), None),
        ]
    );
    stopped(answering).await;
}

/// Which emits `Refusing` refuses.
#[derive(Clone)]
enum Refuse {
    Nothing,
    /// Those on the channel named.
    On(&'static str, TransportError),
    Everything(TransportError),
}

/// A `FaultyTransport` whose emits are refused as `refuse` says, and which is
/// the `FaultyTransport` in all else. Its schedule fails a request's emit,
/// not the emit of an answer.
struct Refusing {
    faulty: FaultyTransport,
    refuse: Mutex<Refuse>,
}

impl Refusing {
    fn over(faulty: &FaultyTransport, refuse: Refuse) -> Arc<Refusing> {
        Arc::new(Refusing {
            faulty: faulty.clone(),
            refuse: Mutex::new(refuse),
        })
    }

    fn refuse(&self, refuse: Refuse) {
        *locked(&self.refuse) = refuse;
    }
}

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
        let refused = match &*locked(&self.refuse) {
            Refuse::Nothing => None,
            Refuse::On(refused, error) => (*refused == channel).then(|| error.clone()),
            Refuse::Everything(error) => Some(error.clone()),
        };
        match refused {
            Some(error) => Box::pin(async move { Err(error) }),
            None => self.faulty.emit(channel, payload, envelope),
        }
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

#[tokio::test]
async fn an_answer_that_cannot_be_sent_ends_nothing() {
    logging();
    let transport = transport();
    let refusing = Refusing::over(
        &transport,
        Refuse::On(
            <<JobLimitsRequested as Request>::Result as Channel>::NAME,
            TransportError::of_status("/bus/emit 503: not now", 503, None),
        ),
    );
    let answering = answering::<JobLimitsRequested>(refusing.clone(), vec![mock()]);
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>("request-1", None));
    turns().await;
    nothing_said(&transport);

    // It goes on answering.
    refusing.refuse(Refuse::Nothing);
    transport.deliver(asked::<JobLimitsRequested>("request-2", None));
    until(|| !transport.emitted().is_empty()).await;
    assert_eq!(
        said(&transport),
        [answer::<JobLimitsRequested>(
            "request-2",
            vec![mock_engine()]
        )]
    );
    stopped(answering).await;
}

#[tokio::test]
async fn a_failure_that_cannot_be_sent_either_ends_nothing() {
    let transport = transport();
    let refusing = Refusing::over(
        &transport,
        Refuse::Everything(TransportError::without_response(
            "/bus/emit got no answer",
            TransportErrorCode::Error,
        )),
    );
    let answering = answering::<JobLimitsRequested>(refusing.clone(), vec![mock()]);
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>("request-1", None));
    turns().await;
    assert!(!answering.is_finished());

    // The next request is answered once the gateway takes an emit again.
    refusing.refuse(Refuse::Nothing);
    transport.deliver(asked::<JobLimitsRequested>("request-2", None));
    until(|| !transport.emitted().is_empty()).await;
    assert_eq!(
        said(&transport),
        [answer::<JobLimitsRequested>(
            "request-2",
            vec![mock_engine()]
        )]
    );
    stopped(answering).await;
}

#[tokio::test(start_paused = true)]
async fn answering_ends_when_the_buss_frames_end() {
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(Arc::new(transport.clone()), vec![mock()]);
    turns().await;
    transport.close().await;
    let ended = tokio::time::timeout(Duration::from_secs(5), answering)
        .await
        .expect("answering ends with the bus's frames");
    assert!(matches!(ended, Ok(Ok(()))), "answering ended as {ended:?}");
}

#[tokio::test]
async fn answering_that_is_dropped_ends_the_reports_it_was_making() {
    let played = Played::answering(Show::Hold);
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(
        Arc::new(transport.clone()),
        vec![Client::played(&played, "llama3")],
    );
    turns().await;
    transport.deliver(asked::<JobLimitsRequested>("request-1", None));
    until(|| played.holding.load(Ordering::SeqCst) == 1).await;
    stopped(answering).await;

    // Nothing is said once it has ended, whatever the provider then answers.
    played.release(Show::Window(8192));
    turns().await;
    nothing_said(&transport);
}

// ── what is logged ──────────────────────────────────────────────────────

/// The one line the test named `test` logs is the row named `row`, filled
/// with `facts` and carrying `carried`.
fn says(test: &str, row: &str, facts: &[(&str, &str)], carried: Value) {
    let Value::Object(carried) = carried else {
        panic!("what a line carries is by name: {carried}");
    };
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let stated = worker_messages(&protocol)
        .expect("the worker's messages are read as their type")
        .logged
        .into_iter()
        .find(|stated| stated.name == row)
        .unwrap_or_else(|| panic!("the worker's messages state no {row}"));
    assert_eq!(logged_by(test), [line_of(&stated, facts, carried)]);
}

#[test]
fn an_engine_whose_limits_cannot_be_learned_is_said_in_the_log_with_why() {
    says(
        "an_engine_that_cannot_be_learned_is_left_out_and_asked_about_again_at_the_next_report",
        "limits-unlearned",
        &[("provider", "ollama"), ("model", "llama3")],
        json!({"reason": "the played provider's window of llama3: refused with status 500"}),
    );
}

#[test]
fn an_engine_whose_limits_are_late_is_said_in_the_log_with_how_long_was_waited() {
    says(
        "a_provider_that_has_not_answered_in_a_second_and_a_half_is_left_out_and_its_answer_is_kept_when_it_comes",
        "limits-late",
        &[
            ("provider", "ollama"),
            ("model", "llama3"),
            (
                "budgetMs",
                &INFERENCE_LIMITS_TIMEOUT.as_millis().to_string(),
            ),
        ],
        json!({}),
    );
}

#[tokio::test]
async fn requests_missed_by_falling_behind_are_counted_and_the_rest_are_answered() {
    logging();
    let transport = transport();
    let answering = answering::<JobLimitsRequested>(Arc::new(transport.clone()), vec![mock()]);
    turns().await;
    // More than the stream holds for a reader that has not come for them.
    for request in 0..STREAM_BACKLOG + 3 {
        transport.deliver(asked::<JobLimitsRequested>(&request.to_string(), None));
    }
    until(|| transport.emitted().len() >= STREAM_BACKLOG).await;
    turns().await;
    stopped(answering).await;

    // The first are the ones it never read.
    let answered: Vec<_> = said(&transport).into_iter().map(|(_, id, _)| id).collect();
    let rest: Vec<_> = (3..STREAM_BACKLOG + 3)
        .map(|request| Some(request.to_string()))
        .collect();
    assert_eq!(answered, rest);
}

#[test]
fn requests_never_read_are_said_in_the_log_by_how_many() {
    says(
        "requests_missed_by_falling_behind_are_counted_and_the_rest_are_answered",
        "limits-missed",
        &[("missed", "3")],
        json!({}),
    );
}

#[test]
fn an_answer_that_cannot_be_sent_is_said_in_the_log_with_why() {
    says(
        "an_answer_that_cannot_be_sent_ends_nothing",
        "limits-unsent",
        &[("operation", JobLimitsRequested::NAME)],
        json!({"error": "/bus/emit 503: not now"}),
    );
}
