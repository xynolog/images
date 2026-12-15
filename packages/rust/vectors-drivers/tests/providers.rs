//! Asking an embedding provider over HTTP, held against a stand-in that
//! plays Ollama or Voyage: a batch cut into requests, how many are made at
//! once, how long each may take, a busy provider asked again, the width
//! measured once, and what a failure says.
//!
//! Every number is Protocol's `specs/src/embedding/requests.json`, read
//! through the SDK as `xynolog_vectors::embedding::policy()`, and never
//! restated here. Each case is run against both drivers: what one did and
//! the other did not would be a difference nobody chose. What is one
//! provider's own (its call, and how its answer is read) is held by the
//! cases named after it.

#![cfg(all(feature = "ollama", feature = "voyage"))]

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::watch;
use tokio::time::Instant;
use xynolog_vectors::embedding::{
    EmbeddingError, EmbeddingProvider, ProviderError, SliceRef, policy,
};
use xynolog_vectors_drivers::ollama::OllamaEmbeddingProvider;
use xynolog_vectors_drivers::voyage::VoyageEmbeddingProvider;

const MODEL: &str = "a-model";
const KEY: &str = "a-key";

/// What the stand-in answers for a text: a vector that says which text it is of.
fn told(text: &str) -> Vec<f64> {
    vec![text.chars().count() as f64, 0.5]
}

/// `count` texts, each of which says which it is.
fn numbered(count: usize) -> Vec<String> {
    (0..count).map(|number| format!("t{number}")).collect()
}

/// Which of `numbered`'s texts a request begins with.
fn first(texts: &[String]) -> usize {
    texts[0][1..].parse().expect("a numbered text")
}

/// `count` texts, each a character longer than the one before.
fn growing(count: usize) -> Vec<String> {
    (1..=count).map(|length| "x".repeat(length)).collect()
}

fn seconds(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds)
}

/// Fail a test that waits on what never comes, rather than hang it.
async fn soon<T>(waited: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(600), waited)
        .await
        .expect("what was waited for came")
}

/// Long enough, in real time, for a request made beyond a bound to arrive.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// A clock moved by hand, about ten times real time. Every case that waits
/// out a request's time or a busy provider's wait runs on it: real requests
/// to the stand-in, and a clock that does not run ahead of them to the next
/// deadline while they are on their way, which a paused clock left to
/// itself does whenever the runtime waits on a socket. Slow enough that a
/// request's way there and back costs a few hundredths of a second of it.
struct Quick(tokio::task::JoinHandle<()>);

impl Quick {
    fn start() -> Quick {
        Quick(tokio::spawn(async {
            loop {
                // A blocking task in flight keeps the paused clock from moving by itself.
                tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(1)))
                    .await
                    .expect("a millisecond passes");
                tokio::time::advance(Duration::from_millis(10)).await;
            }
        }))
    }
}

impl Drop for Quick {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Vendor {
    Ollama,
    Voyage,
}

const BOTH: [Vendor; 2] = [Vendor::Ollama, Vendor::Voyage];

impl Vendor {
    fn name(self) -> &'static str {
        match self {
            Vendor::Ollama => "ollama",
            Vendor::Voyage => "voyage",
        }
    }

    /// The path of the provider's embeddings call.
    fn call(self) -> &'static str {
        match self {
            Vendor::Ollama => "/api/embed",
            Vendor::Voyage => "/v1/embeddings",
        }
    }

    /// How many texts one request carries, and how many requests are made at once.
    fn policy(self) -> (usize, usize) {
        let stated = policy()
            .providers
            .get(self.name())
            .expect("the table states how each provider is asked");
        let size = usize::try_from(stated.texts_per_request).expect("a number of texts");
        let at_once = usize::try_from(stated.at_once).expect("a number of requests");
        (size, at_once)
    }

    /// An answer that holds these vectors, as the provider writes one.
    fn answer(self, vectors: &[Vec<f64>]) -> Value {
        match self {
            Vendor::Ollama => json!({"model": MODEL, "embeddings": vectors}),
            Vendor::Voyage => {
                let data: Vec<Value> = vectors
                    .iter()
                    .enumerate()
                    .map(|(index, embedding)| json!({"object": "embedding", "embedding": embedding, "index": index}))
                    .collect();
                json!({"object": "list", "data": data, "model": MODEL, "usage": {"total_tokens": 1}})
            }
        }
    }

    /// The driver, asking the provider at `origin`.
    fn driver(self, origin: &str) -> Driver {
        tls();
        match self {
            // A trailing slash on the address an operator writes is no part of the call's path.
            Vendor::Ollama => Driver::Ollama(
                OllamaEmbeddingProvider::new(MODEL, &format!("{origin}/")).expect("a driver"),
            ),
            Vendor::Voyage => Driver::Voyage(
                VoyageEmbeddingProvider::new(MODEL, &format!("{origin}{}", self.call()), KEY)
                    .expect("a driver"),
            ),
        }
    }
}

/// Either driver, asked the same way.
enum Driver {
    Ollama(OllamaEmbeddingProvider),
    Voyage(VoyageEmbeddingProvider),
}

impl Driver {
    async fn query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        match self {
            Driver::Ollama(provider) => provider.embed_query(text).await,
            Driver::Voyage(provider) => provider.embed_query(text).await,
        }
    }

    async fn documents(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        match self {
            Driver::Ollama(provider) => provider.embed_documents(texts).await,
            Driver::Voyage(provider) => provider.embed_documents(texts).await,
        }
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        match self {
            Driver::Ollama(provider) => provider.dimensions().await,
            Driver::Voyage(provider) => provider.dimensions().await,
        }
    }
}

/// The failure of one request, which a test expected.
fn failure<T: std::fmt::Debug>(answered: Result<T, EmbeddingError>) -> ProviderError {
    match answered {
        Err(EmbeddingError::Provider(failed)) => failed,
        other => panic!("a request was to fail, and the call answered {other:?}"),
    }
}

/// One request, as it arrived.
#[derive(Debug, Clone)]
struct Asked {
    path: String,
    headers: HeaderMap,
    body: Value,
    texts: Vec<String>,
    at: Instant,
}

/// How the stand-in answers one request.
#[derive(Debug, Clone)]
enum Reply {
    /// The vector `told` of each text, after a while.
    Echo(Duration),
    /// A status that is no success, with this body, after a while.
    Refuse(u16, &'static str, Duration),
    /// Nothing until the test releases the requests held, and then as `Echo`.
    Hold,
    /// A success whose body is this.
    Raw(Value),
    /// A redirect to another path of the stand-in.
    Redirect,
}

type Rule = Arc<dyn Fn(&Asked, usize) -> Reply + Send + Sync>;

/// A count that a request in flight holds one of, until it is answered or let go of.
struct Counted(Arc<AtomicUsize>);

impl Counted {
    fn enter(count: &Arc<AtomicUsize>, most: Option<&Arc<AtomicUsize>>) -> Counted {
        let now = count.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(most) = most {
            most.fetch_max(now, Ordering::SeqCst);
        }
        Counted(Arc::clone(count))
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A provider, played: it keeps every request and answers each as its rule
/// says, given the request and how many came before it.
#[derive(Clone)]
struct Played {
    vendor: Vendor,
    origin: String,
    rule: Rule,
    asked: Arc<Mutex<Vec<Asked>>>,
    arrivals: Arc<watch::Sender<usize>>,
    released: Arc<watch::Sender<u64>>,
    holding: Arc<AtomicUsize>,
    in_flight: Arc<AtomicUsize>,
    most_at_once: Arc<AtomicUsize>,
}

impl Played {
    async fn start(
        vendor: Vendor,
        rule: impl Fn(&Asked, usize) -> Reply + Send + Sync + 'static,
    ) -> Played {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port of this machine");
        let port = listener.local_addr().expect("its address").port();
        let played = Played {
            vendor,
            origin: format!("http://127.0.0.1:{port}"),
            rule: Arc::new(rule),
            asked: Arc::default(),
            arrivals: Arc::new(watch::Sender::new(0)),
            released: Arc::new(watch::Sender::new(0)),
            holding: Arc::default(),
            in_flight: Arc::default(),
            most_at_once: Arc::default(),
        };
        let app = Router::new().fallback(answer).with_state(played.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        played
    }

    fn driver(&self) -> Driver {
        self.vendor.driver(&self.origin)
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().expect("the stand-in's requests").clone()
    }

    fn texts(&self) -> Vec<Vec<String>> {
        self.asked().into_iter().map(|asked| asked.texts).collect()
    }

    /// Wait until `count` requests in all have arrived.
    async fn arrived(&self, count: usize) {
        let mut arrivals = self.arrivals.subscribe();
        soon(arrivals.wait_for(|arrived| *arrived >= count))
            .await
            .expect("the stand-in keeps counting");
    }

    /// Let every request held now be answered.
    fn release(&self) {
        self.released.send_modify(|released| *released += 1);
    }

    fn holding(&self) -> usize {
        self.holding.load(Ordering::SeqCst)
    }
}

async fn answer(
    State(played): State<Played>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body: Value =
        serde_json::from_slice(&body).expect("every request the drivers make is JSON");
    let texts: Vec<String> =
        serde_json::from_value(body["input"].clone()).expect("a request's texts");
    let asked = Asked {
        path: uri.path().to_owned(),
        headers,
        body,
        texts,
        at: Instant::now(),
    };
    let before = {
        let mut all = played.asked.lock().expect("the stand-in's requests");
        all.push(asked.clone());
        all.len() - 1
    };
    let _flying = Counted::enter(&played.in_flight, Some(&played.most_at_once));
    played.arrivals.send_modify(|arrived| *arrived += 1);
    let echo = |asked: &Asked| {
        let vectors: Vec<Vec<f64>> = asked.texts.iter().map(|text| told(text)).collect();
        axum::Json(played.vendor.answer(&vectors)).into_response()
    };
    match (played.rule)(&asked, before) {
        Reply::Echo(after) => {
            tokio::time::sleep(after).await;
            echo(&asked)
        }
        Reply::Refuse(status, said, after) => {
            tokio::time::sleep(after).await;
            let status = StatusCode::from_u16(status).expect("a status");
            (status, said).into_response()
        }
        Reply::Hold => {
            let mut released = played.released.subscribe();
            let held_at = *released.borrow_and_update();
            let _held = Counted::enter(&played.holding, None);
            released
                .wait_for(|now| *now > held_at)
                .await
                .expect("the stand-in keeps releasing");
            echo(&asked)
        }
        Reply::Raw(said) => axum::Json(said).into_response(),
        Reply::Redirect => (
            StatusCode::TEMPORARY_REDIRECT,
            [(header::LOCATION, "/elsewhere")],
        )
            .into_response(),
    }
}

// ── the table ───────────────────────────────────────────────────────────

#[test]
fn every_provider_the_table_states_has_a_driver_here() {
    let stated: BTreeSet<&str> = policy().providers.keys().map(String::as_str).collect();
    let driven: BTreeSet<&str> = BOTH.iter().map(|vendor| vendor.name()).collect();
    assert_eq!(stated, driven);
}

// ── cutting, and the order ──────────────────────────────────────────────

#[tokio::test]
async fn a_batch_is_cut_into_requests_of_at_most_a_slice_each_of_texts_that_follow_one_another() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Echo(Duration::ZERO)).await;
        let (size, _) = vendor.policy();
        // Not a whole number of slices: the last request carries the one text left over.
        let texts = numbered(size * 2 + 1);
        let vectors = played.driver().documents(&texts).await.expect("answered");
        assert_eq!(vectors.len(), texts.len(), "{vendor:?}");
        // Requests made at once may arrive in any order. They are put in the order of their texts here.
        let mut asked = played.texts();
        asked.sort_by_key(|texts| first(texts));
        let cut = [
            texts[..size].to_vec(),
            texts[size..size * 2].to_vec(),
            texts[size * 2..].to_vec(),
        ];
        assert_eq!(asked, cut, "{vendor:?}");
    }
}

#[tokio::test]
async fn the_vectors_are_in_the_order_of_the_texts_whatever_order_the_requests_are_answered_in() {
    for vendor in BOTH {
        let (size, _) = vendor.policy();
        // The later a request's texts, the sooner it is answered.
        let played = Played::start(vendor, move |asked, _| {
            let slice = (asked.texts[0].len() - 1) / size;
            Reply::Echo(Duration::from_millis(100 * (3 - slice as u64)))
        })
        .await;
        let texts = growing(size * 3);
        let vectors = played.driver().documents(&texts).await.expect("answered");
        let stated: Vec<Vec<f64>> = texts.iter().map(|text| told(text)).collect();
        assert_eq!(vectors, stated, "{vendor:?}");
    }
}

#[tokio::test]
async fn no_texts_are_no_requests() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Echo(Duration::ZERO)).await;
        assert_eq!(
            played.driver().documents(&[]).await,
            Ok(Vec::new()),
            "{vendor:?}"
        );
        assert!(played.asked().is_empty(), "{vendor:?}");
    }
}

#[tokio::test]
async fn one_text_is_asked_as_a_batch_of_one() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Echo(Duration::ZERO)).await;
        assert_eq!(
            played.driver().query("a").await,
            Ok(told("a")),
            "{vendor:?}"
        );
        assert_eq!(played.texts(), [["a"]], "{vendor:?}");
    }
}

// ── how many at once ────────────────────────────────────────────────────

#[tokio::test]
async fn no_more_requests_are_made_at_once_than_the_policy_says_however_many_callers_ask() {
    // The bound is the provider's and not a call's: three callers of one provider share it.
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Hold).await;
        let (size, at_once) = vendor.policy();
        let driver = played.driver();
        let (callers, wanted) = (3, 6);
        let texts = numbered(size * 2);
        let batches = futures::future::join_all((0..callers).map(|_| driver.documents(&texts)));
        let waves = async {
            let mut seen = 0;
            while seen < wanted {
                let wave = at_once.min(wanted - seen);
                played.arrived(seen + wave).await;
                settle().await;
                assert_eq!(
                    (played.asked().len(), played.holding()),
                    (seen + wave, wave),
                    "{vendor:?}"
                );
                seen += wave;
                played.release();
            }
        };
        let (answered, ()) = tokio::join!(soon(batches), waves);
        for vectors in answered {
            assert_eq!(vectors.expect("answered").len(), size * 2, "{vendor:?}");
        }
        assert_eq!(
            played.most_at_once.load(Ordering::SeqCst),
            at_once,
            "{vendor:?}"
        );
    }
}

#[tokio::test]
async fn single_texts_wait_their_turn_as_the_requests_of_a_batch_do() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Hold).await;
        let (_, at_once) = vendor.policy();
        let driver = played.driver();
        let texts = growing(at_once + 1);
        let singles = futures::future::join_all(texts.iter().map(|text| driver.query(text)));
        let turns = async {
            played.arrived(at_once).await;
            settle().await;
            assert_eq!(
                (played.asked().len(), played.holding()),
                (at_once, at_once),
                "{vendor:?}"
            );
            played.release();
            played.arrived(at_once + 1).await;
            played.release();
        };
        let (answered, ()) = tokio::join!(soon(singles), turns);
        let stated: Vec<Result<Vec<f64>, EmbeddingError>> =
            texts.iter().map(|text| Ok(told(text))).collect();
        assert_eq!(answered, stated, "{vendor:?}");
    }
}

// ── how long a request may take ─────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_request_not_answered_in_its_time_fails_as_one_that_was_reached() {
    let _clock = Quick::start();
    let deadline = policy().request_seconds;
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Hold).await;
        let began = Instant::now();
        let late = failure(soon(played.driver().documents(&["a".to_owned()])).await);
        let took = began.elapsed();
        assert!(
            took >= Duration::from_secs(deadline) && took < Duration::from_secs(deadline + 1),
            "{vendor:?}: the request was given up after {took:?}"
        );
        assert_eq!(
            late,
            ProviderError {
                provider: vendor.name(),
                status: None,
                reached: true,
                model: MODEL.into(),
                body: format!("no answer within {deadline} seconds"),
                slice: Some(SliceRef {
                    index: 0,
                    start: 0,
                    end: 1
                }),
            }
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_that_waited_its_turn_has_its_whole_time() {
    // Each request is answered after more than half of a request's time, and the last one waits behind the first:
    // it is answered later after its batch began than one request may take, and that is no failure.
    let _clock = Quick::start();
    let deadline = Duration::from_secs(policy().request_seconds);
    let slow = deadline.mul_f64(0.6);
    for vendor in BOTH {
        let played = Played::start(vendor, move |_, _| Reply::Echo(slow)).await;
        let (size, at_once) = vendor.policy();
        let texts = numbered(size * (at_once + 1));
        let began = Instant::now();
        let vectors = soon(played.driver().documents(&texts))
            .await
            .expect("answered");
        assert_eq!(vectors.len(), texts.len(), "{vendor:?}");
        let last = played.asked().last().expect("a request").at;
        assert!(
            last - began >= slow,
            "{vendor:?}: the last request did not wait for a turn"
        );
        assert!(began.elapsed() > deadline, "{vendor:?}");
    }
}

// ── failures ────────────────────────────────────────────────────────────

#[tokio::test]
async fn a_request_that_fails_fails_its_batch_and_says_which_request_it_was() {
    for vendor in BOTH {
        let (size, _) = vendor.policy();
        let played = Played::start(vendor, move |asked, _| {
            if first(&asked.texts) == size {
                Reply::Refuse(500, "boom", Duration::ZERO)
            } else {
                Reply::Echo(Duration::ZERO)
            }
        })
        .await;
        let failed = failure(played.driver().documents(&numbered(size * 2)).await);
        let said = failed.to_string();
        assert_eq!(
            failed,
            ProviderError {
                provider: vendor.name(),
                status: Some(500),
                reached: true,
                model: MODEL.into(),
                body: "boom".into(),
                slice: Some(SliceRef {
                    index: 1,
                    start: size,
                    end: size * 2
                }),
            }
        );
        // The status is in the message too, so that a line of a log reads by itself.
        assert!(said.contains("500"), "{said}");
    }
}

#[tokio::test]
async fn a_request_that_fails_ends_the_others_and_those_that_waited_are_never_made() {
    for vendor in BOTH {
        let (size, at_once) = vendor.policy();
        // The last of the requests made at once is the one refused.
        let failing = at_once - 1;
        let played = Played::start(vendor, move |asked, _| {
            if first(&asked.texts) == size * failing {
                Reply::Refuse(500, "boom", Duration::from_millis(300))
            } else {
                Reply::Hold
            }
        })
        .await;
        let failed =
            failure(soon(played.driver().documents(&numbered(size * (at_once + 2)))).await);
        assert_eq!(failed.status, Some(500), "{vendor:?}");
        let slice = SliceRef {
            index: failing,
            start: size * failing,
            end: size * (failing + 1),
        };
        assert_eq!(failed.slice, Some(slice), "{vendor:?}");
        // The two that waited for a turn are never made.
        settle().await;
        assert_eq!(played.asked().len(), at_once, "{vendor:?}");
    }
}

#[tokio::test]
async fn a_caller_that_leaves_ends_its_requests_and_nothing_more_is_asked_for_it() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Hold).await;
        let (size, at_once) = vendor.policy();
        let driver = played.driver();
        let texts = numbered(size * (at_once + 2));
        tokio::select! {
            answered = driver.documents(&texts) => panic!("{vendor:?}: a held batch was answered: {answered:?}"),
            () = played.arrived(at_once) => {}
        }
        settle().await;
        assert_eq!(played.asked().len(), at_once, "{vendor:?}");
    }
}

#[tokio::test]
async fn a_provider_that_is_not_listening_was_not_reached() {
    for vendor in BOTH {
        // Nothing listens on port 1 of this machine.
        let unreached = failure(vendor.driver("http://127.0.0.1:1").query("a").await);
        assert_eq!(
            (unreached.status, unreached.reached),
            (None, false),
            "{vendor:?}"
        );
        assert_eq!(
            (unreached.provider, unreached.model.as_str()),
            (vendor.name(), MODEL)
        );
    }
}

#[tokio::test]
async fn a_connection_that_ends_unanswered_was_reached() {
    for vendor in BOTH {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port of this machine");
        let origin = format!("http://{}", listener.local_addr().expect("its address"));
        tokio::spawn(async move {
            let (mut connection, _) = listener.accept().await.expect("a connection");
            let mut read = [0; 1024];
            let _ = connection.read(&mut read).await;
            // Dropped, unanswered.
        });
        let broken = failure(vendor.driver(&origin).query("a").await);
        assert_eq!((broken.status, broken.reached), (None, true), "{vendor:?}");
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed_so_texts_go_nowhere_the_caller_did_not_name() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Redirect).await;
        let refused = failure(played.driver().query("a").await);
        assert_eq!(refused.status, Some(307), "{vendor:?}");
        let paths: Vec<String> = played.asked().into_iter().map(|asked| asked.path).collect();
        assert_eq!(paths, [vendor.call()], "{vendor:?}");
    }
}

#[tokio::test]
async fn a_refusal_that_does_not_say_the_provider_is_busy_fails_the_request_at_once() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Refuse(500, "boom", Duration::ZERO)).await;
        let refused = failure(played.driver().documents(&["a".to_owned()]).await);
        assert_eq!(refused.status, Some(500), "{vendor:?}");
        assert_eq!(played.asked().len(), 1, "{vendor:?}");
    }
}

// ── a busy provider ─────────────────────────────────────────────────────

fn busy_statuses() -> Vec<u16> {
    policy().busy.statuses.clone()
}

fn busy_waits() -> Vec<Duration> {
    policy()
        .busy
        .again_after_seconds
        .iter()
        .map(|wait| Duration::from_secs(*wait))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_says_it_is_busy_is_asked_again_after_the_first_wait_and_then_answers() {
    let _clock = Quick::start();
    for vendor in BOTH {
        for status in busy_statuses() {
            let played = Played::start(vendor, move |_, before| match before {
                0 => Reply::Refuse(status, "busy", Duration::ZERO),
                _ => Reply::Echo(Duration::ZERO),
            })
            .await;
            let vectors = soon(played.driver().documents(&["a".to_owned()])).await;
            assert_eq!(vectors, Ok(vec![told("a")]), "{vendor:?} {status}");
            let asked = played.asked();
            assert_eq!(asked.len(), 2, "{vendor:?} {status}");
            let waited = asked[1].at - asked[0].at;
            let wait = busy_waits()[0];
            assert!(
                waited >= wait && waited < wait + seconds(0.5),
                "{vendor:?} {status}: {waited:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_stays_busy_is_asked_once_and_once_after_each_wait_and_the_failure_is_its_last_answer()
 {
    let _clock = Quick::start();
    for vendor in BOTH {
        let status = busy_statuses()[0];
        let played = Played::start(vendor, move |_, _| {
            Reply::Refuse(status, "busy", Duration::ZERO)
        })
        .await;
        let busy = failure(soon(played.driver().documents(&["a".to_owned()])).await);
        assert_eq!(
            (busy.status, busy.body.as_str()),
            (Some(status), "busy"),
            "{vendor:?}"
        );
        assert_eq!(
            busy.slice,
            Some(SliceRef {
                index: 0,
                start: 0,
                end: 1
            }),
            "{vendor:?}"
        );
        let asked = played.asked();
        assert_eq!(asked.len(), busy_waits().len() + 1, "{vendor:?}");
        for (attempt, wait) in busy_waits().into_iter().enumerate() {
            let waited = asked[attempt + 1].at - asked[attempt].at;
            assert!(
                waited >= wait && waited < wait + seconds(0.5),
                "{vendor:?} {attempt}: {waited:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_busy_answer_that_leaves_no_time_for_the_wait_is_the_failure_and_nothing_more_is_asked() {
    let _clock = Quick::start();
    let deadline = Duration::from_secs(policy().request_seconds);
    // Answered so late that the first wait would end after the request's time.
    let late = deadline - busy_waits()[0] + seconds(0.5);
    for vendor in BOTH {
        let status = busy_statuses()[0];
        let played = Played::start(vendor, move |_, _| Reply::Refuse(status, "busy", late)).await;
        let busy = failure(soon(played.driver().documents(&["a".to_owned()])).await);
        assert_eq!(
            (busy.status, busy.body.as_str()),
            (Some(status), "busy"),
            "{vendor:?}"
        );
        assert_eq!(played.asked().len(), 1, "{vendor:?}");
    }
}

#[tokio::test]
async fn a_query_of_a_busy_provider_fails_at_once_and_is_not_asked_again() {
    for vendor in BOTH {
        let status = busy_statuses()[0];
        let played = Played::start(vendor, move |_, _| {
            Reply::Refuse(status, "busy", Duration::ZERO)
        })
        .await;
        let busy = failure(played.driver().query("a").await);
        assert_eq!(busy.status, Some(status), "{vendor:?}");
        assert_eq!(played.asked().len(), 1, "{vendor:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_keeps_its_turn_while_it_waits_to_ask_a_busy_provider_again() {
    // A busy provider is not helped by another request in this one's place.
    let _clock = Quick::start();
    for vendor in BOTH {
        let (size, at_once) = vendor.policy();
        let status = busy_statuses()[0];
        // The first texts are refused once, whichever of the requests made at once arrives first.
        let refused = AtomicBool::new(false);
        let played = Played::start(vendor, move |asked, _| match first(&asked.texts) {
            0 if !refused.swap(true, Ordering::SeqCst) => {
                Reply::Refuse(status, "busy", Duration::ZERO)
            }
            0 => Reply::Echo(Duration::ZERO),
            _ => Reply::Hold,
        })
        .await;
        let driver = played.driver();
        let texts = numbered(size * (at_once + 1));
        let turns = async {
            // The first request asked again is the one asked after every turn was taken: none was given up for it.
            played.arrived(at_once + 1).await;
            let firsts: Vec<usize> = played.texts().iter().map(|texts| first(texts)).collect();
            assert_eq!(firsts[at_once], 0, "{vendor:?}: {firsts:?}");
            played.release();
            played.arrived(at_once + 2).await;
            played.release();
        };
        let (answered, ()) = tokio::join!(soon(driver.documents(&texts)), turns);
        assert_eq!(answered.expect("answered").len(), texts.len(), "{vendor:?}");
    }
}

// ── the width ───────────────────────────────────────────────────────────

#[tokio::test]
async fn the_width_is_measured_by_asking_the_provider_for_one_vector_as_a_query() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Echo(Duration::ZERO)).await;
        assert_eq!(played.driver().dimensions().await, Ok(2), "{vendor:?}");
        assert_eq!(played.texts(), [["dimension probe"]], "{vendor:?}");
        if vendor == Vendor::Voyage {
            assert_eq!(played.asked()[0].body["input_type"], "query");
        }
    }
}

#[tokio::test]
async fn it_is_measured_once_and_callers_that_ask_at_once_share_the_measuring() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Hold).await;
        let driver = played.driver();
        let measuring = async {
            played.arrived(1).await;
            settle().await;
            assert_eq!(played.asked().len(), 1, "{vendor:?}");
            played.release();
        };
        let (one, other, third, ()) = tokio::join!(
            driver.dimensions(),
            driver.dimensions(),
            driver.dimensions(),
            measuring
        );
        assert_eq!([one, other, third], [Ok(2), Ok(2), Ok(2)], "{vendor:?}");
        assert_eq!(driver.dimensions().await, Ok(2), "{vendor:?}");
        assert_eq!(played.asked().len(), 1, "{vendor:?}");
    }
}

#[tokio::test]
async fn a_measuring_that_failed_is_not_kept() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, before| match before {
            0 => Reply::Refuse(500, "boom", Duration::ZERO),
            _ => Reply::Echo(Duration::ZERO),
        })
        .await;
        let driver = played.driver();
        assert_eq!(
            failure(driver.dimensions().await).status,
            Some(500),
            "{vendor:?}"
        );
        assert_eq!(driver.dimensions().await, Ok(2), "{vendor:?}");
        assert_eq!(played.asked().len(), 2, "{vendor:?}");
    }
}

#[tokio::test]
async fn a_caller_that_leaves_while_the_width_is_measured_leaves_the_measuring_to_the_others() {
    for vendor in BOTH {
        let played = Played::start(vendor, |_, _| Reply::Hold).await;
        let driver = played.driver();
        tokio::select! {
            measured = driver.dimensions() => panic!("{vendor:?}: a held measuring was answered: {measured:?}"),
            () = played.arrived(1) => {}
        }
        let measuring = async {
            settle().await;
            // The next caller shares the measuring the one that left began: nothing more is asked.
            assert_eq!(played.asked().len(), 1, "{vendor:?}");
            played.release();
        };
        let (measured, ()) = tokio::join!(soon(driver.dimensions()), measuring);
        assert_eq!(measured, Ok(2), "{vendor:?}");
        assert_eq!(played.asked().len(), 1, "{vendor:?}");
    }
}

// ── each provider's own call ────────────────────────────────────────────

#[tokio::test]
async fn an_ollama_request_is_one_post_of_the_model_and_the_texts_and_of_nothing_else() {
    let played = Played::start(Vendor::Ollama, |_, _| Reply::Echo(Duration::ZERO)).await;
    let driver = played.driver();
    driver.query("a").await.expect("answered");
    driver
        .documents(&["b".to_owned(), "c".to_owned()])
        .await
        .expect("answered");
    // Nothing says what the texts are for: Ollama's call has no member for it.
    let bodies: Vec<Value> = played.asked().into_iter().map(|asked| asked.body).collect();
    let stated = [
        json!({"model": MODEL, "input": ["a"]}),
        json!({"model": MODEL, "input": ["b", "c"]}),
    ];
    assert_eq!(bodies, stated);
    let paths: BTreeSet<String> = played.asked().into_iter().map(|asked| asked.path).collect();
    assert_eq!(paths, BTreeSet::from(["/api/embed".to_owned()]));
}

#[tokio::test]
async fn a_voyage_request_is_one_post_with_the_key_as_a_bearer_token_saying_what_its_texts_are_for()
{
    let played = Played::start(Vendor::Voyage, |_, _| Reply::Echo(Duration::ZERO)).await;
    let driver = played.driver();
    driver.query("a").await.expect("answered");
    driver.documents(&["b".to_owned()]).await.expect("answered");
    let asked = played.asked();
    let bodies: Vec<&Value> = asked.iter().map(|asked| &asked.body).collect();
    let stated = [
        json!({"model": MODEL, "input": ["a"], "input_type": "query"}),
        json!({"model": MODEL, "input": ["b"], "input_type": "document"}),
    ];
    assert_eq!(bodies, stated.iter().collect::<Vec<_>>());
    for each in &asked {
        assert_eq!(each.path, "/v1/embeddings");
        let bearer = each
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|said| said.to_str().ok());
        assert_eq!(bearer, Some(format!("Bearer {KEY}").as_str()));
    }
}

#[tokio::test]
async fn each_voyage_vector_is_put_at_its_index_whatever_order_voyage_lists_the_items_in() {
    let listed = json!({"data": [
        {"index": 2, "embedding": [3.0]},
        {"index": 0, "embedding": [1.0]},
        {"index": 1, "embedding": [2.0]},
    ]});
    let played = Played::start(Vendor::Voyage, move |_, _| Reply::Raw(listed.clone())).await;
    let texts: Vec<String> = ["a", "b", "c"].map(str::to_owned).to_vec();
    let vectors = played.driver().documents(&texts).await;
    assert_eq!(vectors, Ok(vec![vec![1.0], vec![2.0], vec![3.0]]));
}

#[tokio::test]
async fn a_vector_is_read_as_numbers_whether_the_provider_wrote_them_whole_or_not() {
    for vendor in BOTH {
        let written = match vendor {
            Vendor::Ollama => json!({"embeddings": [[1, 2.5, -3]]}),
            Vendor::Voyage => json!({"data": [{"index": 0, "embedding": [1, 2.5, -3]}]}),
        };
        let played = Played::start(vendor, move |_, _| Reply::Raw(written.clone())).await;
        assert_eq!(
            played.driver().query("a").await,
            Ok(vec![1.0, 2.5, -3.0]),
            "{vendor:?}"
        );
    }
}

#[tokio::test]
async fn an_answer_that_does_not_hold_a_vector_for_each_text_is_a_failure_and_no_vector_is_made_of_it()
 {
    let unread_ollama = "the answer is not an object whose `embeddings` is a list of vectors";
    let unread_voyage = "the answer is not an object whose `data` is a list of items, each an `index` and an `embedding`";
    let cases = [
        (Vendor::Ollama, json!([]), unread_ollama.to_owned()),
        (
            Vendor::Ollama,
            json!({"embedding": [[1.0], [2.0]]}),
            unread_ollama.to_owned(),
        ),
        (
            Vendor::Ollama,
            json!({"embeddings": [["1"], [2.0]]}),
            unread_ollama.to_owned(),
        ),
        (
            Vendor::Ollama,
            json!({"embeddings": [[1.0]]}),
            "the answer's vectors number 1, and the texts sent 2".to_owned(),
        ),
        (
            Vendor::Ollama,
            json!({"embeddings": [[1.0], []]}),
            "the answer holds a vector of no numbers".to_owned(),
        ),
        (
            Vendor::Voyage,
            json!({"embeddings": [[1.0], [2.0]]}),
            unread_voyage.to_owned(),
        ),
        (
            Vendor::Voyage,
            json!({"data": [{"index": 0}, {"index": 1}]}),
            unread_voyage.to_owned(),
        ),
        (
            Vendor::Voyage,
            json!({"data": [{"index": 0, "embedding": [1.0]}]}),
            "the answer's 1 items are not one for each of the 2 texts sent".to_owned(),
        ),
        (
            Vendor::Voyage,
            json!({"data": [{"index": 0, "embedding": [1.0]}, {"index": 0, "embedding": [2.0]}]}),
            "the answer's 2 items are not one for each of the 2 texts sent".to_owned(),
        ),
        (
            Vendor::Voyage,
            json!({"data": [{"index": -1, "embedding": [1.0]}, {"index": 1, "embedding": [2.0]}]}),
            "the answer's 2 items are not one for each of the 2 texts sent".to_owned(),
        ),
        (
            Vendor::Voyage,
            json!({"data": [{"index": 0, "embedding": [1.0]}, {"index": 1, "embedding": []}]}),
            "the answer holds a vector of no numbers".to_owned(),
        ),
    ];
    for (vendor, written, said) in cases {
        let answered = written.clone();
        let played = Played::start(vendor, move |_, _| Reply::Raw(answered.clone())).await;
        let unread = failure(
            played
                .driver()
                .documents(&["a".to_owned(), "b".to_owned()])
                .await,
        );
        let stated = ProviderError {
            provider: vendor.name(),
            status: Some(200),
            reached: true,
            model: MODEL.into(),
            body: said,
            slice: Some(SliceRef {
                index: 0,
                start: 0,
                end: 2,
            }),
        };
        assert_eq!(unread, stated, "{vendor:?} {written}");
    }
}

#[tokio::test]
async fn a_refusal_is_a_failure_that_has_its_status_and_what_the_provider_said() {
    // A model Ollama does not have is a 404, and a key Voyage does not take a 401: the model is on the failure
    // whatever the provider said.
    let cases = [
        (
            Vendor::Ollama,
            404,
            r#"{"error":"model \"a-model\" not found, try pulling it first"}"#,
        ),
        (
            Vendor::Voyage,
            401,
            r#"{"detail":"Provided API key is invalid."}"#,
        ),
        (Vendor::Ollama, 500, "boom"),
        (Vendor::Voyage, 500, "boom"),
    ];
    for (vendor, status, said) in cases {
        let played = Played::start(vendor, move |_, _| {
            Reply::Refuse(status, said, Duration::ZERO)
        })
        .await;
        let refused = failure(played.driver().query("a").await);
        let stated = ProviderError {
            provider: vendor.name(),
            status: Some(status),
            reached: true,
            model: MODEL.into(),
            body: said.into(),
            slice: Some(SliceRef {
                index: 0,
                start: 0,
                end: 1,
            }),
        };
        assert_eq!(refused, stated, "{vendor:?}");
    }
}
