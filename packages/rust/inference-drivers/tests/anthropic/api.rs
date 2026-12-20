//! Anthropic's API, played: enough of it, as its version 2026-10-21 has it,
//! to answer what the driver asks with what a test scripted, and to keep
//! what it was sent (`provider.py`'s `Anthropic`).
//!
//! It plays the Models API, and a generation answered whole or as a stream
//! of events, whichever was asked for. A generation that sends
//! `temperature`, `top_p` or `top_k` is refused, on every model, as that
//! version refuses it. A request no test scripted an answer for fails the
//! test as the stand-in is dropped.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::Response;
use futures::{StreamExt, stream};
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

/// One request, as it arrived.
#[derive(Clone)]
pub struct Asked {
    /// Its method and its path, as it was sent: `GET /v1/models/claude-x`.
    pub what: String,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub at: Instant,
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

/// A refusal as the API states one. It asks to be asked again at once, so a
/// test of what is asked again does not wait.
pub fn refused(status: u16, message: &str) -> Answer {
    told(status, message, &[("retry-after-ms", "1")])
}

/// A refusal as the API states one, whose headers say `beside` beside.
pub fn told(status: u16, message: &str, beside: &[(&str, &str)]) -> Answer {
    let error = json!({"type": "error", "error": {"type": "played_error", "message": message}});
    let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
    headers.extend(
        beside
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
    );
    Answer::Said {
        status,
        headers,
        body: Bytes::from(error.to_string()),
    }
}

/// What the Models API answers of a model that holds a reply to a schema.
pub fn model_info(max_input_tokens: u64, max_tokens: u64) -> Value {
    json!({
        "type": "model",
        "id": "claude-played",
        "display_name": "Claude, played",
        "created_at": "2026-01-01T00:00:00Z",
        "lifecycle": "active",
        "max_input_tokens": max_input_tokens,
        "max_tokens": max_tokens,
        "capabilities": {
            "batch": {"supported": true},
            "citations": {"supported": true},
            "structured_outputs": {"supported": true},
        },
    })
}

/// What a model answers a generation with: sent whole, or as a stream of
/// events, as the request asked.
#[derive(Debug, Clone)]
pub struct Reply {
    pub content: Vec<Value>,
    pub stop_reason: Option<&'static str>,
    pub stop_details: Value,
    pub usage: Value,
}

/// A reply of one text block, which ended its turn, having read ten tokens
/// and written five.
pub fn reply(text: &str) -> Reply {
    Reply {
        content: vec![json!({"type": "text", "text": text})],
        stop_reason: Some("end_turn"),
        stop_details: Value::Null,
        usage: json!({"input_tokens": 10, "output_tokens": 5}),
    }
}

impl Reply {
    pub fn stopped(self, stop_reason: Option<&'static str>) -> Reply {
        Reply {
            stop_reason,
            ..self
        }
    }

    pub fn counted(self, usage: Value) -> Reply {
        Reply { usage, ..self }
    }

    /// The reply as one message: `content` and how it ended are `None` in
    /// the message a stream begins with, which has come to neither yet.
    fn message(&self, model: &Value, ended: bool) -> Value {
        json!({
            "id": "msg_played",
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": if ended { self.content.clone() } else { Vec::new() },
            "stop_reason": if ended { json!(self.stop_reason) } else { Value::Null },
            "stop_details": if ended { self.stop_details.clone() } else { Value::Null },
            "stop_sequence": null,
            "usage": self.usage,
        })
    }

    /// The reply as the events of a stream: each block's text in two
    /// pieces, with a ping between them.
    pub fn events(&self, model: &Value) -> Vec<Value> {
        let mut events = vec![json!({
            "type": "message_start",
            "message": self.message(model, false),
        })];
        for (index, block) in self.content.iter().enumerate() {
            // The member a block of this kind is written in, and the delta that writes it.
            let (member, kind) = match block["type"].as_str().expect("a block's type") {
                "text" => ("text", "text_delta"),
                "thinking" => ("thinking", "thinking_delta"),
                other => panic!("the stand-in streams no block of type {other}"),
            };
            let written: Vec<char> = block[member].as_str().expect("text").chars().collect();
            let (begun, rest) = written.split_at(written.len() / 2);
            let delta = |piece: &[char]| {
                json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": {"type": kind, member: piece.iter().collect::<String>()},
                })
            };
            events.extend([
                json!({
                    "type": "content_block_start",
                    "index": index,
                    "content_block": {"type": block["type"], member: ""},
                }),
                delta(begun),
                json!({"type": "ping"}),
                delta(rest),
                json!({"type": "content_block_stop", "index": index}),
            ]);
        }
        events.extend([
            json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": self.stop_reason,
                    "stop_details": self.stop_details,
                    "stop_sequence": null,
                },
                "usage": {"output_tokens": self.usage["output_tokens"]},
            }),
            json!({"type": "message_stop"}),
        ]);
        events
    }
}

/// An event of a stream, as it is sent: named by its own type.
pub fn event(data: &Value) -> Bytes {
    let name = data["type"].as_str().expect("an event's type");
    Bytes::from(format!("event: {name}\ndata: {data}\n\n"))
}

/// A stream of `events`, each a piece of its own, which ends as an answer
/// ends.
pub fn streaming(events: &[Value]) -> Answer {
    Answer::Streamed {
        status: 200,
        pieces: events.iter().map(event).collect(),
        ended: Ended::Whole,
    }
}

/// A stream of `events`, with `silence` before each.
pub fn slowly(events: &[Value], silence: Duration) -> Answer {
    Answer::Slow {
        pieces: events.iter().map(event).collect(),
        silence,
    }
}

/// What a generation is answered with.
#[derive(Clone)]
pub enum Scripted {
    Reply(Reply),
    Answer(Answer),
}

impl From<Reply> for Scripted {
    fn from(reply: Reply) -> Scripted {
        Scripted::Reply(reply)
    }
}

impl From<Answer> for Scripted {
    fn from(answer: Answer) -> Scripted {
        Scripted::Answer(answer)
    }
}

struct Played {
    model: Mutex<Answer>,
    models: Mutex<VecDeque<Answer>>,
    scripted: Mutex<VecDeque<Scripted>>,
    asked: Mutex<Vec<Asked>>,
    unscripted: Mutex<Vec<String>>,
    arrival: Notify,
    released: watch::Sender<Option<Answer>>,
    left: watch::Sender<bool>,
}

/// A stand-in for Anthropic's API, at a port of its own.
pub struct Anthropic {
    pub origin: String,
    played: Arc<Played>,
}

impl Anthropic {
    /// A stand-in whose Models API states 200,000 tokens read and 64,000
    /// written, and which is scripted no generation.
    pub async fn stood_in() -> Anthropic {
        // What a binary that links the driver installs at its start.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let played = Arc::new(Played {
            model: Mutex::new(saying(200, &model_info(200_000, 64_000))),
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
            .fallback(answered)
            .with_state(Arc::clone(&played));
        tokio::spawn(async move { axum::serve(listener, app).await });
        Anthropic { origin, played }
    }

    /// What the Models API answers from now on.
    pub fn set_model(&self, answer: Answer) {
        *self.played.model.lock().expect("the model") = answer;
    }

    /// What the next requests of the Models API are answered with, in
    /// order, before what it answers from then on.
    pub fn script_models(&self, answers: impl IntoIterator<Item = Answer>) {
        self.played
            .models
            .lock()
            .expect("the script")
            .extend(answers);
    }

    /// What the next generations are answered with, in order, after those
    /// already scripted.
    pub fn script<S: Into<Scripted>>(&self, answers: impl IntoIterator<Item = S>) {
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

    /// The method and the path of every request, in order.
    pub fn whats(&self) -> Vec<String> {
        self.asked().into_iter().map(|asked| asked.what).collect()
    }

    /// Every generation, in order.
    pub fn messages(&self) -> Vec<Asked> {
        let mut asked = self.asked();
        asked.retain(|asked| asked.what == "POST /v1/messages");
        asked
    }

    /// The body of every generation, in order.
    pub fn generations(&self) -> Vec<Value> {
        self.messages().iter().map(Asked::json).collect()
    }

    /// Every request of the Models API, in order.
    pub fn retrievals(&self) -> Vec<Asked> {
        let mut asked = self.asked();
        asked.retain(|asked| asked.what.starts_with("GET /v1/models/"));
        asked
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

impl Drop for Anthropic {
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

async fn answered(State(played): State<Arc<Played>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, usize::MAX)
        .await
        .expect("a request's whole body");
    let asked = Asked {
        what: format!("{} {}", parts.method, parts.uri.path()),
        headers: parts.headers,
        body,
        at: Instant::now(),
    };
    let generation = {
        let mut all = played.asked.lock().expect("the requests");
        all.push(asked.clone());
        all.iter()
            .filter(|each| each.what == "POST /v1/messages")
            .count()
    };
    played.arrival.notify_waiters();
    let mut answer = if parts.method == Method::GET && asked.what.starts_with("GET /v1/models/") {
        let next = played.models.lock().expect("the script").pop_front();
        next.unwrap_or_else(|| played.model.lock().expect("the model").clone())
    } else if asked.what == "POST /v1/messages" {
        generated(&played, &asked.json(), generation)
    } else {
        unscripted(&played, asked.what)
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

/// What the stand-in answers the generation asked for by `body`, the
/// `generation`th.
fn generated(played: &Played, body: &Value, generation: usize) -> Answer {
    for parameter in ["temperature", "top_p", "top_k"] {
        if body.get(parameter).is_some() {
            let refusal = format!("`{parameter}` is not accepted in API version 2026-10-21");
            return told(400, &refusal, &[]);
        }
    }
    let scripted = played.scripted.lock().expect("the script").pop_front();
    let reply = match scripted {
        None => return unscripted(played, format!("generation {generation}")),
        Some(Scripted::Answer(answer)) => return answer,
        Some(Scripted::Reply(reply)) => reply,
    };
    let model = &body["model"];
    let (kind, said) = if body.get("stream") == Some(&Value::Bool(true)) {
        let events: Vec<Bytes> = reply.events(model).iter().map(event).collect();
        ("text/event-stream", Bytes::from(events.concat()))
    } else {
        let message = reply.message(model, true);
        ("application/json", Bytes::from(message.to_string()))
    };
    Answer::Said {
        status: 200,
        headers: vec![
            ("content-type".to_owned(), kind.to_owned()),
            ("request-id".to_owned(), format!("req_played_{generation}")),
        ],
        body: said,
    }
}

fn unscripted(played: &Played, what: String) -> Answer {
    played
        .unscripted
        .lock()
        .expect("what was unscripted")
        .push(what);
    // A status no request is made again for.
    told(400, "the stand-in has no answer scripted", &[])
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
