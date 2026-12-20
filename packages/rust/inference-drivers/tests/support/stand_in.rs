//! A hosted provider's API, played over HTTP, as far as every provider's is
//! alike: it answers each request with what a test scripted, and keeps the
//! request as it arrived. What a request of one provider asks for, and how
//! that provider writes an answer, is its own `Api`.
//!
//! A request no test scripted an answer for fails the test as the stand-in
//! is dropped.

use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use futures::{StreamExt, stream};
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

/// One provider's API.
pub trait Api: Sized + Send + Sync + 'static {
    /// What a model of it writes.
    type Reply: Clone + Send + Into<Scripted<Self>>;

    /// What a request asks for, by its method and its path, and `None` where
    /// the API has nothing there.
    fn asks(what: &str) -> Option<Asks>;

    /// What the API states of any model, until a test says otherwise, and
    /// `None` where it states nothing of one.
    fn model() -> Option<Value>;

    /// The body of a refusal of `status`, in the words `message`.
    fn refusal(status: u16, message: &str) -> Value;

    /// `reply` as the API writes it to the request `asked`, the `nth`
    /// generation, or its refusal of a request it takes from no one.
    fn written(reply: &Self::Reply, asked: &Asked, nth: usize) -> Answer;
}

/// What a request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// What the API states of a model.
    Model,
    /// A generation.
    Generation,
}

/// One request, as it arrived.
#[derive(Clone)]
pub struct Asked {
    /// Its method and its path, as it was sent: `GET /v1/models/claude-x`.
    pub what: String,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub at: Instant,
    /// The address it came from: a connection's own, which no other has.
    pub from: SocketAddr,
}

impl Asked {
    /// Its body, which is JSON.
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("a request's body is JSON")
    }

    /// The header `name`, where the request has it.
    pub fn header(&self, name: &str) -> Option<&str> {
        let value = self.headers.get(name)?;
        Some(value.to_str().expect("a header of text"))
    }
}

/// What the provider does with one request.
#[derive(Clone)]
pub enum Answer {
    /// Answers it, whole.
    Said {
        status: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    },
    /// Answers it with a body in these pieces: a stream of events, or a body
    /// that does not all come.
    Streamed {
        status: u16,
        pieces: Vec<Bytes>,
        ended: Ended,
    },
    /// Answers it with a stream of events in these pieces, and says nothing
    /// for `silence` before each.
    Slow {
        pieces: Vec<Bytes>,
        silence: Duration,
    },
    /// Says nothing until `release`, or until the client leaves.
    Held,
    /// Ends the connection without a word.
    HungUp,
}

/// How a stream of events ends, once its pieces are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// As an answer ends.
    Whole,
    /// The connection is dropped before the answer ends.
    Dropped,
}

/// An answer whose body is `value`.
pub fn saying(status: u16, value: &Value) -> Answer {
    Answer::Said {
        status,
        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
        body: Bytes::from(value.to_string()),
    }
}

/// An answer whose body is `text`, which says of itself that it is a page.
pub fn page(status: u16, text: &str) -> Answer {
    Answer::Said {
        status,
        headers: vec![("content-type".to_owned(), "text/html".to_owned())],
        body: Bytes::from(text.to_owned()),
    }
}

/// What a generation is answered with.
pub enum Scripted<P: Api> {
    Reply(P::Reply),
    Answer(Answer),
}

// Not derived: that would ask it of `P`, which is an API and no value.
impl<P: Api> Clone for Scripted<P> {
    fn clone(&self) -> Scripted<P> {
        match self {
            Scripted::Reply(reply) => Scripted::Reply(reply.clone()),
            Scripted::Answer(answer) => Scripted::Answer(answer.clone()),
        }
    }
}

impl<P: Api> From<Answer> for Scripted<P> {
    fn from(answer: Answer) -> Scripted<P> {
        Scripted::Answer(answer)
    }
}

struct Played<P: Api> {
    model: Mutex<Option<Answer>>,
    models: Mutex<VecDeque<Answer>>,
    scripted: Mutex<VecDeque<Scripted<P>>>,
    asked: Mutex<Vec<Asked>>,
    unscripted: Mutex<Vec<String>>,
    arrival: Notify,
    released: watch::Sender<Option<Answer>>,
    left: watch::Sender<bool>,
}

/// A stand-in for the API `P`, at a port of its own.
pub struct StandIn<P: Api> {
    pub origin: String,
    played: Arc<Played<P>>,
}

impl<P: Api> StandIn<P> {
    /// A stand-in that states `P`'s model of every model, and is scripted no
    /// generation.
    pub async fn stood_in() -> StandIn<P> {
        // What a binary that links the driver installs at its start.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let played = Arc::new(Played {
            model: Mutex::new(P::model().map(|stated| saying(200, &stated))),
            models: Mutex::default(),
            scripted: Mutex::default(),
            asked: Mutex::default(),
            unscripted: Mutex::default(),
            arrival: Notify::new(),
            released: watch::Sender::new(None),
            left: watch::Sender::new(false),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let origin = format!("http://{}", listener.local_addr().expect("its address"));
        let app = Router::new()
            .fallback(answered::<P>)
            .with_state(Arc::clone(&played))
            .into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await });
        StandIn { origin, played }
    }

    /// A refusal as the API states one, whose headers say `beside` beside.
    pub fn told(status: u16, message: &str, beside: &[(&str, &str)]) -> Answer {
        let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
        headers.extend(
            beside
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        Answer::Said {
            status,
            headers,
            body: Bytes::from(P::refusal(status, message).to_string()),
        }
    }

    /// A refusal as the API states one. It asks to be asked again at once,
    /// so a test of what is asked again does not wait.
    pub fn refused(status: u16, message: &str) -> Answer {
        StandIn::<P>::told(status, message, &[("retry-after-ms", "1")])
    }

    /// What the API answers of a model from now on.
    pub fn set_model(&self, answer: Answer) {
        *self.played.model.lock().expect("the model") = Some(answer);
    }

    /// What the next requests for a model are answered with, in order,
    /// before what is answered from then on.
    pub fn script_models(&self, answers: impl IntoIterator<Item = Answer>) {
        self.played
            .models
            .lock()
            .expect("the script")
            .extend(answers);
    }

    /// What the next generations are answered with, in order, after those
    /// already scripted.
    pub fn script<S: Into<Scripted<P>>>(&self, answers: impl IntoIterator<Item = S>) {
        self.played
            .scripted
            .lock()
            .expect("the script")
            .extend(answers.into_iter().map(Into::into));
    }

    /// Every request, in the order they came.
    pub fn asked(&self) -> Vec<Asked> {
        self.played.asked.lock().expect("the requests").clone()
    }

    /// Every request that asks for this, in order.
    pub fn asked_for(&self, asks: Asks) -> Vec<Asked> {
        let mut asked = self.asked();
        asked.retain(|asked| P::asks(&asked.what) == Some(asks));
        asked
    }

    /// The method and the path of every request, in order.
    pub fn whats(&self) -> Vec<String> {
        self.asked().into_iter().map(|asked| asked.what).collect()
    }

    /// The body of every generation, in order.
    pub fn generations(&self) -> Vec<Value> {
        let asked = self.asked_for(Asks::Generation);
        asked.iter().map(Asked::json).collect()
    }

    /// How many connections the requests came on.
    pub fn connections(&self) -> usize {
        let from: BTreeSet<SocketAddr> = self.asked().iter().map(|asked| asked.from).collect();
        from.len()
    }

    /// Waits until `count` requests have arrived.
    pub async fn arrived(&self, count: usize) {
        loop {
            let arrival = self.played.arrival.notified();
            if self.asked().len() >= count {
                return;
            }
            arrival.await;
        }
    }

    /// Answers every held request with `answer`.
    pub fn release(&self, answer: Answer) {
        self.played.released.send_replace(Some(answer));
    }

    /// Whether a client left while its request was held.
    pub fn was_left(&self) -> bool {
        *self.played.left.borrow()
    }

    /// Waits until a client leaves while its request is held.
    pub async fn left(&self) {
        let mut left = self.played.left.subscribe();
        left.wait_for(|left| *left)
            .await
            .expect("the stand-in stands");
    }
}

impl<P: Api> Drop for StandIn<P> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let unscripted = self.played.unscripted.lock().expect("what was unscripted");
        assert!(
            unscripted.is_empty(),
            "asked what no test scripted: {unscripted:?}"
        );
    }
}

/// Says that a client left, where its request is dropped while it is held:
/// `None` once the request is released.
struct Leaving<'a>(Option<&'a watch::Sender<bool>>);

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        if let Some(left) = self.0 {
            left.send_replace(true);
        }
    }
}

async fn answered<P: Api>(
    State(played): State<Arc<Played<P>>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, usize::MAX)
        .await
        .expect("a request's whole body");
    let asked = Asked {
        what: format!("{} {}", parts.method, parts.uri.path()),
        headers: parts.headers,
        body,
        at: Instant::now(),
        from,
    };
    let asks = P::asks(&asked.what);
    let nth = {
        let mut all = played.asked.lock().expect("the requests");
        all.push(asked.clone());
        let alike = all.iter().filter(|each| P::asks(&each.what) == asks);
        alike.count()
    };
    played.arrival.notify_waiters();
    let mut answer = match asks {
        Some(Asks::Model) => {
            let next = played.models.lock().expect("the script").pop_front();
            next.or_else(|| played.model.lock().expect("the model").clone())
                .unwrap_or_else(|| unscripted(&played, asked.what))
        }
        Some(Asks::Generation) => {
            let next = played.scripted.lock().expect("the script").pop_front();
            match next {
                Some(Scripted::Answer(answer)) => answer,
                Some(Scripted::Reply(reply)) => P::written(&reply, &asked, nth),
                None => unscripted(&played, format!("generation {nth}")),
            }
        }
        None => unscripted(&played, asked.what),
    };
    if let Answer::Held = answer {
        let mut leaving = Leaving(Some(&played.left));
        let mut released = played.released.subscribe();
        let said = released
            .wait_for(Option::is_some)
            .await
            .expect("the stand-in stands")
            .clone();
        leaving.0 = None;
        answer = said.expect("what it was released with");
    }
    sent(answer)
}

fn unscripted<P: Api>(played: &Played<P>, what: String) -> Answer {
    played
        .unscripted
        .lock()
        .expect("what was unscripted")
        .push(what);
    // A status no request is made again for.
    StandIn::<P>::told(400, "the stand-in has no answer scripted", &[])
}

/// An answer that says it is a stream of events, with `body`.
fn events(body: Body) -> Response {
    let mut response = Response::new(body);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    response
}

fn sent(answer: Answer) -> Response {
    match answer {
        Answer::Said {
            status,
            headers,
            body,
        } => {
            let mut response = Response::new(Body::from(body));
            *response.status_mut() = StatusCode::from_u16(status).expect("a status");
            for (name, value) in headers {
                response.headers_mut().insert(
                    HeaderName::try_from(name).expect("a header's name"),
                    HeaderValue::from_str(&value).expect("a header's value"),
                );
            }
            response
        }
        Answer::Streamed {
            status,
            pieces,
            ended,
        } => {
            let dropped = stream::iter((ended == Ended::Dropped).then_some(())).then(|()| async {
                // What came before is sent first: a server that is never kept waiting sends nothing of it.
                tokio::task::yield_now().await;
                Err(io::Error::other("the connection is dropped here"))
            });
            let pieces = stream::iter(pieces.into_iter().map(Ok)).chain(dropped);
            let mut response = events(Body::from_stream(pieces));
            *response.status_mut() = StatusCode::from_u16(status).expect("a status");
            response
        }
        Answer::Slow { pieces, silence } => events(Body::from_stream(stream::iter(pieces).then(
            move |piece| async move {
                tokio::time::sleep(silence).await;
                Ok::<_, io::Error>(piece)
            },
        ))),
        // The task that serves the connection ends with it, and prints nothing.
        Answer::HungUp => std::panic::resume_unwind(Box::new("hung up")),
        Answer::Held => unreachable!("a held request is answered with what it is released with"),
    }
}

/// The caller's schema of one element.
pub fn element() -> Map<String, Value> {
    let element = json!({
        "type": "object",
        "properties": {"exact": {"type": "string"}},
        "required": ["exact"],
        "additionalProperties": false,
    });
    let Value::Object(element) = element else {
        unreachable!("an element's schema is an object");
    };
    element
}
