//! An Ollama, played: the two calls the driver makes of one (`POST
//! /api/show`, `POST /api/generate`), answered with what a test scripted,
//! and everything it was sent, kept (`provider.py`'s `Ollama`).
//!
//! A generation no test scripted an answer for, and a request of any other
//! path, fails the test as the stand-in is dropped.

use std::collections::{HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};

use crate::soon;

pub const SHOW: &str = "POST /api/show";
pub const GENERATE: &str = "POST /api/generate";

/// One request, as it arrived.
#[derive(Debug, Clone)]
pub struct Asked {
    /// Its method and its path.
    pub what: String,
    pub headers: HeaderMap,
    /// Its body, which is JSON.
    pub body: Value,
    /// The address it came from: a connection's own, which no other has.
    pub from: SocketAddr,
}

/// What an Ollama does with one request.
#[derive(Debug, Clone)]
pub enum Answer {
    Said(StatusCode, String),
    /// Says nothing until `release`, or until the client leaves.
    Held,
    /// Ends the connection without a word.
    HungUp,
}

/// An answer whose body is `value`.
pub fn saying(value: &Value) -> Answer {
    Answer::Said(StatusCode::OK, value.to_string())
}

/// A refusal with `status`, whose body is `said`.
pub fn refused(status: u16, said: &str) -> Answer {
    let status = StatusCode::from_u16(status).expect("a status");
    Answer::Said(status, said.to_owned())
}

/// What `/api/show` answers for a model whose metadata is `model_info`.
pub fn shown(model_info: &Value) -> Answer {
    saying(&json!({"model_info": model_info}))
}

/// What `/api/show` answers for a model with a window of `tokens`.
pub fn window(tokens: u64) -> Answer {
    shown(&json!({"general.architecture": "llama", "llama.context_length": tokens}))
}

/// What `/api/generate` answers: the model said `response`, and stopped of
/// itself. Each member of `beside` stands beside these, or in the place of
/// the one of its name.
pub fn generated(response: &str, beside: &Value) -> Answer {
    let mut said = json!({"response": response, "done": true, "done_reason": "stop"});
    for (name, value) in beside.as_object().expect("members, by name") {
        said[name] = value.clone();
    }
    saying(&said)
}

struct Played {
    show: Mutex<Answer>,
    scripted: Mutex<VecDeque<Answer>>,
    asked: Mutex<Vec<Asked>>,
    unscripted: Mutex<Vec<String>>,
    arrival: Notify,
    released: watch::Sender<Option<Answer>>,
    left: watch::Sender<bool>,
}

/// A stand-in for an Ollama, at a port of its own.
pub struct Ollama {
    pub origin: String,
    played: Arc<Played>,
}

fn locked<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().expect("no holder panicked")
}

impl Ollama {
    /// An Ollama that answers `/api/show` with `show`, and is scripted no
    /// generation.
    pub async fn showing(show: Answer) -> Ollama {
        // What a binary that links the driver installs as it starts.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let played = Arc::new(Played {
            show: Mutex::new(show),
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
            .fallback(answered)
            .with_state(Arc::clone(&played))
            .into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ollama { origin, played }
    }

    /// An Ollama whose models have a window of 8192 tokens, and which answers
    /// the next generations with `answers`, in order.
    pub async fn scripted(answers: impl IntoIterator<Item = Answer>) -> Ollama {
        let ollama = Ollama::showing(window(8192)).await;
        ollama.script(answers);
        ollama
    }

    /// What `/api/show` answers from now on.
    pub fn show(&self, answer: Answer) {
        *locked(&self.played.show) = answer;
    }

    /// The answers the next generations get, in order, after those already
    /// scripted.
    pub fn script(&self, answers: impl IntoIterator<Item = Answer>) {
        locked(&self.played.scripted).extend(answers);
    }

    /// Every request, in the order they came.
    pub fn asked(&self) -> Vec<Asked> {
        locked(&self.played.asked).clone()
    }

    /// The body of every `POST /api/show`, in order.
    pub fn shows(&self) -> Vec<Value> {
        self.of(SHOW)
    }

    /// The body of every `POST /api/generate`, in order.
    pub fn generations(&self) -> Vec<Value> {
        self.of(GENERATE)
    }

    /// How many connections the requests of `what` came on.
    pub fn connections(&self, what: &str) -> usize {
        let asked = self.asked().into_iter();
        let of_what = asked.filter(|asked| asked.what == what);
        of_what
            .map(|asked| asked.from)
            .collect::<HashSet<_>>()
            .len()
    }

    fn of(&self, what: &str) -> Vec<Value> {
        let mut asked = self.asked();
        asked.retain(|asked| asked.what == what);
        asked.into_iter().map(|asked| asked.body).collect()
    }

    /// Wait until `count` requests of `what` have arrived.
    pub async fn arrived(&self, what: &str, count: usize) {
        soon(async {
            loop {
                let arrival = self.played.arrival.notified();
                if self.of(what).len() >= count {
                    return;
                }
                arrival.await;
            }
        })
        .await;
    }

    /// Answer every held request with `answer`.
    pub fn release(&self, answer: Answer) {
        self.played.released.send_replace(Some(answer));
    }

    /// Whether a client has left while its request was held.
    pub fn was_left(&self) -> bool {
        *self.played.left.borrow()
    }

    /// Wait until a client leaves while its request is held.
    pub async fn left(&self) {
        let mut left = self.played.left.subscribe();
        soon(left.wait_for(|left| *left))
            .await
            .expect("the stand-in stands");
    }
}

impl Drop for Ollama {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let unscripted = locked(&self.played.unscripted);
        assert!(
            unscripted.is_empty(),
            "asked what no test scripted: {unscripted:?}"
        );
    }
}

/// A request held, whose client leaves where this is dropped before it is
/// released: the server drops what answers a connection its client closed.
struct Holding<'a> {
    left: &'a watch::Sender<bool>,
    released: bool,
}

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        if !self.released {
            self.left.send_replace(true);
        }
    }
}

async fn answered(
    State(played): State<Arc<Played>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let what = format!("{method} {}", uri.path());
    locked(&played.asked).push(Asked {
        what: what.clone(),
        headers,
        body: serde_json::from_slice(&body).expect("a request's body is JSON"),
        from,
    });
    played.arrival.notify_waiters();
    let scripted = match what.as_str() {
        SHOW => Some(locked(&played.show).clone()),
        GENERATE => locked(&played.scripted).pop_front(),
        _ => None,
    };
    let answer = scripted.unwrap_or_else(|| {
        locked(&played.unscripted).push(what);
        refused(500, "the stand-in has no answer scripted")
    });
    match answer {
        Answer::Held => {
            let mut holding = Holding {
                left: &played.left,
                released: false,
            };
            let mut released = played.released.subscribe();
            let answer = released
                .wait_for(Option::is_some)
                .await
                .expect("the stand-in stands")
                .clone();
            holding.released = true;
            said(answer.expect("a held request is released with an answer"))
        }
        answer => said(answer),
    }
}

fn said(answer: Answer) -> Response {
    match answer {
        Answer::Said(status, body) => (status, body).into_response(),
        // The connection's task ends with it, and prints nothing.
        Answer::HungUp => std::panic::resume_unwind(Box::new("hung up")),
        Answer::Held => unreachable!("a held request is released with an answer that is said"),
    }
}
