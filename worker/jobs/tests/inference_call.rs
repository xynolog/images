//! The bound on a call to a model: ten minutes, a report every fifteen
//! seconds while it is awaited, and a span around it.
//!
//! Unbounded, one request that never settles would hold its engine for good.
//! These hold the bound: a call that never answers becomes an ordinary
//! failure of its job, one that answers is passed through untouched, a
//! model's own failure is not taken for the bound's, and a caller that stops
//! waiting ends the call. The clock is Tokio's, paused: nothing here waits.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use opentelemetry::trace::{SpanId, SpanKind, Status, TraceContextExt};
use opentelemetry::{Context, global};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, timeout};
use xynolog::protocol_data::service_telemetry_telemetry;
use xynolog::types::{InferenceLimits, InferenceProvider, KbDid};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{InferenceError, ProviderStatusError};
use xynolog_inference_drivers::mock::{MockInferenceClient, Replies};
use xynolog_logging::testing::{logged_by, logging};
use xynolog_worker_jobs::failure::CallError;
use xynolog_worker_jobs::inference_call::{bounded_generate_structured, bounded_generate_text};

/// The bound, and how often a call that is awaited says so.
const BOUND: Duration = Duration::from_secs(10 * 60);
const INTERVAL: Duration = Duration::from_secs(15);

fn kb(named: &str) -> KbDid {
    KbDid::new(format!("did:web:{named}.example")).expect("a knowledge base's DID")
}

fn element() -> Map<String, Value> {
    Map::from_iter([("type".to_owned(), json!("object"))])
}

/// What a generation waits on before it answers.
enum Before {
    Nothing,
    /// It never answers.
    Forever,
    /// It answers once it is told to.
    Told(Arc<Notify>),
    Failure(InferenceError),
}

/// A client whose every generation first waits on what the test gives it,
/// and that keeps how it went: how many of its calls were ended before they
/// answered, and the span each was asked in.
struct Asked {
    before: Before,
    ended: AtomicUsize,
    inside: Mutex<Vec<SpanId>>,
}

/// Counts a call that is dropped before it answers.
struct Waiting<'a>(&'a AtomicUsize, bool);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if !self.1 {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl Asked {
    fn waiting_on(before: Before) -> Asked {
        Asked {
            before,
            ended: AtomicUsize::new(0),
            inside: Mutex::new(Vec::new()),
        }
    }

    fn ended(&self) -> usize {
        self.ended.load(Ordering::SeqCst)
    }

    async fn held(&self) -> Result<(), InferenceError> {
        self.inside
            .lock()
            .expect("the spans")
            .push(Context::current().span().span_context().span_id());
        let mut waiting = Waiting(&self.ended, false);
        match &self.before {
            Before::Nothing => {}
            Before::Forever => std::future::pending().await,
            Before::Told(told) => told.notified().await,
            Before::Failure(failure) => {
                waiting.1 = true;
                return Err(failure.clone());
            }
        }
        waiting.1 = true;
        Ok(())
    }
}

impl InferenceClient for Asked {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        "bound-model"
    }

    fn max_concurrency(&self) -> usize {
        1
    }

    fn verify_detection_yield(&self) -> bool {
        false
    }

    fn sends_temperature(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        panic!("the bound asks for no limits")
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        panic!("the bound asks nothing of a schema")
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        self.held().await?;
        Ok(InferenceResponse {
            text: "ok".to_owned(),
            stop_reason: "end_turn".to_owned(),
            usage: None,
        })
    }

    async fn generate_structured(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
        _element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        self.held().await?;
        Ok(StructuredResponse {
            items: Vec::new(),
            stop_reason: "end_turn".to_owned(),
            usage: None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Structured,
}

const BOTH: [Kind; 2] = [Kind::Text, Kind::Structured];

/// A call of `kind`, bounded, and why the model is to have stopped.
async fn bounded(
    kind: Kind,
    kb: &KbDid,
    model: &Asked,
    on_heartbeat: impl FnMut(),
) -> Result<String, CallError> {
    match kind {
        Kind::Text => Ok(
            bounded_generate_text(kb, model, "p", 100, 0.1, on_heartbeat)
                .await?
                .stop_reason,
        ),
        Kind::Structured => {
            Ok(
                bounded_generate_structured(kb, model, "p", 100, 0.1, &element(), on_heartbeat)
                    .await?
                    .stop_reason,
            )
        }
    }
}

fn overloaded() -> InferenceError {
    InferenceError::ProviderStatus(ProviderStatusError::new("model exploded".to_owned(), 529))
}

// ── the answer ──────────────────────────────────────────────────────────

#[tokio::test]
async fn an_answer_in_time_is_passed_through_and_the_model_is_asked_what_the_caller_asked() {
    let kb = kb("answered");
    let limits = Limits {
        wire: InferenceLimits {
            accepts_temperature: None,
            ..InferenceLimits::new(8192, 8192)
        },
        output_tokens_per_hour: None,
    };
    let model = MockInferenceClient::new(
        Replies::of("hello", "end_turn").then(r#"[{"exact": "a"}]"#, "end_turn"),
        limits,
    );
    let text = bounded_generate_text(&kb, &model, "say", 100, 0.1, || {})
        .await
        .expect("an answer");
    assert_eq!(
        (text.text.as_str(), text.stop_reason.as_str()),
        ("hello", "end_turn")
    );
    let structured = bounded_generate_structured(&kb, &model, "list", 4242, 0.0, &element(), || {})
        .await
        .expect("an answer");
    assert_eq!(structured.items, [json!({"exact": "a"})]);
    let asked: Vec<_> = model
        .calls()
        .into_iter()
        .map(|call| {
            (
                call.prompt,
                call.max_tokens,
                call.temperature,
                call.element_schema,
            )
        })
        .collect();
    assert_eq!(
        asked,
        [
            ("say".to_owned(), 100, 0.1, None),
            ("list".to_owned(), 4242, 0.0, Some(element())),
        ]
    );
}

// ── the bound ───────────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_call_not_answered_in_ten_minutes_is_ended_and_fails_as_the_bound_s_own_failure() {
    let kb = kb("unanswered");
    for kind in BOTH {
        let model = Asked::waiting_on(Before::Forever);
        let mut call = Box::pin(bounded(kind, &kb, &model, || {}));
        assert!(
            timeout(BOUND - Duration::from_secs(1), &mut call)
                .await
                .is_err(),
            "{kind:?}: ended early"
        );
        assert_eq!(model.ended(), 0, "{kind:?}");
        let failure = timeout(Duration::from_secs(2), &mut call)
            .await
            .expect("ended at its bound")
            .expect_err("no answer");
        assert!(
            matches!(failure, CallError::TimedOut(_)),
            "{kind:?}: {failure:?}"
        );
        assert_eq!(
            failure.to_string(),
            "Inference call timed out after 10 minutes (ollama:bound-model) \
             — failing the job to keep the claim loop live"
        );
        // Ended, and not left: the request to the provider is torn down with what awaited it.
        assert_eq!(model.ended(), 1, "{kind:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_model_s_own_failure_is_the_call_s_as_it_was() {
    let kb = kb("failing");
    for kind in BOTH {
        let model = Asked::waiting_on(Before::Failure(overloaded()));
        let failure = bounded(kind, &kb, &model, || {})
            .await
            .expect_err("a failure");
        let CallError::Inference(InferenceError::ProviderStatus(refused)) = &failure else {
            panic!("{kind:?}: {failure:?}");
        };
        assert_eq!(
            (refused.status, failure.to_string().as_str()),
            (529, "model exploded")
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_stops_waiting_ends_the_call_and_nothing_reports_of_it_afterwards() {
    let kb = kb("left");
    for kind in BOTH {
        let model = Asked::waiting_on(Before::Forever);
        let beats = AtomicUsize::new(0);
        let left = timeout(
            Duration::from_secs(1),
            bounded(kind, &kb, &model, || {
                beats.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .await;
        assert!(left.is_err(), "{kind:?}");
        assert_eq!(model.ended(), 1, "{kind:?}");
        sleep(INTERVAL * 4).await;
        assert_eq!(beats.load(Ordering::SeqCst), 0, "{kind:?}");
    }
}

// ── what a call takes of the stack ──────────────────────────────────────

/// What a generation of [`Weighty`]'s keeps while it waits.
const WEIGHT: usize = 64 * 1024;

/// A client whose every generation is big, as a provider's grows with what
/// its driver does.
struct Weighty;

impl Weighty {
    async fn held<Answer>(&self) -> Result<Answer, InferenceError> {
        let kept = [0_u8; WEIGHT];
        std::future::pending::<()>().await;
        std::hint::black_box(kept);
        unreachable!("it waits forever")
    }
}

impl InferenceClient for Weighty {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        "weighty-model"
    }

    fn max_concurrency(&self) -> usize {
        1
    }

    fn verify_detection_yield(&self) -> bool {
        false
    }

    fn sends_temperature(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        panic!("the bound asks for no limits")
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        panic!("the bound asks nothing of a schema")
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        self.held().await
    }

    async fn generate_structured(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
        _element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        self.held().await
    }
}

#[test]
fn a_call_is_no_bigger_for_what_the_model_s_client_keeps_while_it_waits() {
    let (kb, element) = (kb("weighed"), element());
    assert!(size_of_val(&Weighty.generate_text("p", 100, 0.1)) >= WEIGHT);
    assert!(size_of_val(&Weighty.generate_structured("p", 100, 0.0, &element)) >= WEIGHT);

    let text = bounded_generate_text(&kb, &Weighty, "p", 100, 0.1, || {});
    let structured = bounded_generate_structured(&kb, &Weighty, "p", 100, 0.0, &element, || {});
    let sizes = [size_of_val(&text), size_of_val(&structured)];
    assert!(sizes.iter().all(|size| *size < WEIGHT), "{sizes:?}");
}

// ── the report while a call is awaited ──────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_call_that_is_awaited_reports_every_fifteen_seconds() {
    let kb = kb("awaited");
    for kind in BOTH {
        let began = Instant::now();
        let model = Asked::waiting_on(Before::Forever);
        let mut beats = Vec::new();
        // Two minutes of one call: well inside the bound, and far past any reader's patience with silence.
        let _ = timeout(
            Duration::from_secs(121),
            bounded(kind, &kb, &model, || beats.push(began.elapsed().as_secs())),
        )
        .await;
        assert_eq!(beats, [15, 30, 45, 60, 75, 90, 105, 120], "{kind:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_reports_stop_once_the_call_is_answered_and_one_answered_at_once_has_none() {
    let kb = kb("told");
    for kind in BOTH {
        let beats = AtomicUsize::new(0);
        let beat = || {
            beats.fetch_add(1, Ordering::SeqCst);
        };
        bounded(kind, &kb, &Asked::waiting_on(Before::Nothing), beat)
            .await
            .expect("an answer");
        sleep(INTERVAL * 4).await;
        assert_eq!(beats.load(Ordering::SeqCst), 0, "{kind:?}");

        let told = Arc::new(Notify::new());
        let model = Asked::waiting_on(Before::Told(told.clone()));
        let answered = async {
            sleep(INTERVAL * 4 + Duration::from_secs(1)).await;
            told.notify_one();
        };
        let (answer, ()) = tokio::join!(bounded(kind, &kb, &model, beat), answered);
        assert_eq!(answer.expect("an answer"), "end_turn");
        assert_eq!(beats.load(Ordering::SeqCst), 4, "{kind:?}");
        sleep(INTERVAL * 8).await;
        assert_eq!(beats.load(Ordering::SeqCst), 4, "{kind:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_reports_stop_once_the_bound_has_ended_the_call() {
    let kb = kb("bound");
    for kind in BOTH {
        let beats = AtomicUsize::new(0);
        bounded(kind, &kb, &Asked::waiting_on(Before::Forever), || {
            beats.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .expect_err("no answer");
        let made = beats.load(Ordering::SeqCst);
        assert_eq!(
            made, 39,
            "{kind:?}: one every fifteen seconds before the tenth minute is out"
        );
        sleep(INTERVAL * 8).await;
        assert_eq!(beats.load(Ordering::SeqCst), made, "{kind:?}");
    }
}

// ── the span ────────────────────────────────────────────────────────────

/// The process's spans, exported to memory: the first call installs the
/// provider every span is made by.
fn installed() -> &'static (SdkTracerProvider, InMemorySpanExporter) {
    static INSTALLED: OnceLock<(SdkTracerProvider, InMemorySpanExporter)> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        global::set_tracer_provider(provider.clone());
        (provider, exporter)
    })
}

/// The spans that name `kb`, in the order they ended, each with its
/// attributes as text.
fn spans_of(kb: &KbDid) -> Vec<(SpanData, BTreeMap<String, String>)> {
    let (provider, exporter) = installed();
    provider.force_flush().expect("the spans are exported");
    exporter
        .get_finished_spans()
        .expect("the spans are kept")
        .into_iter()
        .map(|span| {
            let attributes: BTreeMap<String, String> = span
                .attributes
                .iter()
                .map(|said| (said.key.to_string(), said.value.to_string()))
                .collect();
            (span, attributes)
        })
        .filter(|(_, attributes)| {
            attributes.get("xynolog.kb").map(String::as_str) == Some(kb.as_str())
        })
        .collect()
}

#[tokio::test]
async fn each_call_is_a_span_the_table_lists_of_its_kind_and_with_its_attributes() {
    installed();
    let kb = kb("traced");
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let table = service_telemetry_telemetry(&protocol).expect("the table is read as its type");
    for (kind, name) in [
        (Kind::Text, "inference:text"),
        (Kind::Structured, "inference:structured"),
    ] {
        let model = Asked::waiting_on(Before::Nothing);
        bounded(kind, &kb, &model, || {}).await.expect("an answer");
        let (span, attributes) = spans_of(&kb).pop().expect("a span");
        assert_eq!(span.name, name);
        // The provider is asked inside the span: what a driver records of the request is a part of it.
        assert_eq!(
            *model.inside.lock().expect("the spans"),
            [span.span_context.span_id()]
        );
        let expected = BTreeMap::from(
            [
                ("xynolog.kb", kb.as_str()),
                ("inference.provider", "ollama"),
                ("inference.model", "bound-model"),
                ("inference.max_tokens", "100"),
            ]
            .map(|(key, value)| (key.to_owned(), value.to_owned())),
        );
        assert_eq!(attributes, expected);
        let row = table
            .spans
            .iter()
            .find(|row| row.name == name)
            .expect("the table lists the span");
        assert_eq!(row.kind.as_str(), "internal");
        assert_eq!(span.span_kind, SpanKind::Internal);
        assert_eq!(
            attributes.keys().cloned().collect::<BTreeSet<_>>(),
            row.attributes
                .iter()
                .map(|listed| listed.key.clone())
                .collect()
        );
        assert_eq!(span.status, Status::Unset);
    }
}

#[tokio::test(start_paused = true)]
async fn a_failure_is_recorded_on_the_span_of_the_call_it_ended() {
    installed();
    for kind in BOTH {
        for (named, before, words) in [
            ("failed", Before::Failure(overloaded()), "model exploded"),
            (
                "ran-out",
                Before::Forever,
                "Inference call timed out after 10 minutes",
            ),
        ] {
            let kb = kb(&format!("{named}-{kind:?}").to_lowercase());
            bounded(kind, &kb, &Asked::waiting_on(before), || {})
                .await
                .expect_err("a failure");
            let [(span, _)] = &spans_of(&kb)[..] else {
                panic!("{named} {kind:?}: one span");
            };
            let Status::Error { description } = &span.status else {
                panic!("{named} {kind:?}: {:?}", span.status);
            };
            assert!(description.starts_with(words), "{description}");
            let recorded: Vec<String> = span
                .events
                .iter()
                .filter(|event| event.name == "exception")
                .flat_map(|event| event.attributes.iter())
                .filter(|said| said.key.as_str() == "exception.message")
                .map(|said| said.value.to_string())
                .collect();
            assert!(
                matches!(&recorded[..], [message] if message.starts_with(words)),
                "{recorded:?}"
            );
        }
    }
}

// ── the log ─────────────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn logging_a_call_its_bound_ended() {
    logging();
    for kind in BOTH {
        bounded(
            kind,
            &kb("logged"),
            &Asked::waiting_on(Before::Forever),
            || {},
        )
        .await
        .expect_err("no answer");
    }
}

#[test]
fn the_bound_ending_a_call_is_logged_once_with_what_it_ended_and_its_bound() {
    let line = json!({
        "level": "warn",
        "message": "Aborting in-flight inference call at the timeout bound",
        "provider": "ollama",
        "model": "bound-model",
        "label": "ollama:bound-model",
        "boundMs": "600000",
    });
    let logged: Vec<Value> = logged_by("logging_a_call_its_bound_ended")
        .into_iter()
        .map(Value::Object)
        .collect();
    assert_eq!(logged, [line.clone(), line]);
}

#[tokio::test(start_paused = true)]
async fn logging_a_call_answered_in_time_and_one_its_caller_left() {
    logging();
    for kind in BOTH {
        let kb = kb("unlogged");
        bounded(kind, &kb, &Asked::waiting_on(Before::Nothing), || {})
            .await
            .expect("an answer");
        let model = Asked::waiting_on(Before::Forever);
        let left = timeout(INTERVAL, bounded(kind, &kb, &model, || {})).await;
        assert!(left.is_err());
    }
}

#[test]
fn nothing_is_logged_of_a_call_answered_in_time_or_of_one_its_caller_left() {
    assert_eq!(
        logged_by("logging_a_call_answered_in_time_and_one_its_caller_left"),
        []
    );
}
