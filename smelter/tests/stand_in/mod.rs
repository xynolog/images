//! What a Smelter that starts reaches before it follows anything, stood in
//! for over real HTTP/1.1: the issuer it signs in at, the gateway that names
//! its agent and holds its streams, the knowledge base that answers there
//! which it is, and the vector index it reaches after.
//!
//! The gateway answers as `protocol/contract/TRANSPORT-HTTP.md` states it:
//! the agent's own account, and the two wire primitives, the stream written
//! as § Wire framing states. Its routes, what it is sent and what it answers
//! are the SDK's (`xynolog::gateway_http`, `xynolog::types`); the issuer's
//! are OIDC's. The knowledge base answers `browse:kb-requested` on the stream
//! that asked it, as the domain a test says, or, while it is away, with the
//! `peer-unavailable` failure the gateway answers where nothing answers. The
//! vector index refuses to be reached: what is reached after it is not these
//! tests'.
//!
//! `done` is what the Smelter did there, in order: its sign-in, each stream
//! it opened by the channels it named, each request it asked, each stream it
//! closed, and its index reached.

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use xynolog::channels::{BrowseKbRequested, Channel, Request};
use xynolog::gateway_http::{EMIT_ON_BUS, GET_CURRENT_USER, Method, Route, SUBSCRIBE_TO_BUS};
use xynolog::read_as;
use xynolog::types::{
    BrowseKbResult, BusEmitAccepted, BusEmitRequest, BusEventMessageEvent, BusFrame,
    BusSubscribeRequest, CommandError, CommandErrorCode, KbDescription, UserId, UserResponse,
};

/// The channel the knowledge base answers which it is on.
type Answered = <BrowseKbRequested as Request>::Result;
/// The channel a failure to answer which it is comes on.
type Failed = <BrowseKbRequested as Request>::Failure;

/// The path of the issuer's realm at the stand-in.
const REALM: &str = "/realms/xynolog";

/// The token the issuer grants: opaque, so nothing schedules its renewal.
const ISSUED: &str = "issued";

/// What the gateway names the Smelter's agent.
const AGENT: &str = "did:web:example.github.io:example-kb:agents:xynolog-smelter";

/// How long a stream's close is waited for: see `StoodIn`.
const CLOSES_WITHIN: Duration = Duration::from_secs(10);

/// The knowledge base at the gateway, as a test says it answers which it is.
pub struct KnowledgeBase {
    domain: &'static str,
    away: bool,
}

impl KnowledgeBase {
    /// One that answers as the knowledge base of `domain`.
    pub fn as_domain(domain: &'static str) -> KnowledgeBase {
        KnowledgeBase {
            domain,
            away: false,
        }
    }

    /// One nothing answers for yet. A Smelter that asks it is told to stop,
    /// as a supervisor tells it, the first time it asks.
    pub fn away(domain: &'static str) -> KnowledgeBase {
        KnowledgeBase { domain, away: true }
    }
}

struct Seen {
    done: Vec<String>,
    /// The stream that is open, as what is written on it.
    stream: Option<mpsc::UnboundedSender<String>>,
    /// The Smelter, once it is started.
    smelter: Option<u32>,
}

struct Shared {
    knowledge_base: KnowledgeBase,
    seen: Mutex<Seen>,
    /// How many streams are open.
    open: watch::Sender<usize>,
}

impl Shared {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().expect("no stand-in panics holding it")
    }

    fn did(&self, what: String) {
        self.seen().done.push(what);
    }
}

/// The issuer, the gateway and the knowledge base on one port, and the
/// vector index on another.
///
/// A stream's close and the index's being reached travel on two connections,
/// and the first sent can be the second seen: the index says nothing until
/// every stream opened is seen closed, or `CLOSES_WITHIN` passes. A Smelter
/// that closed its stream before it reached its index has had it seen closed
/// by then; one that would close it only once its index answered closes it
/// after.
pub struct StoodIn {
    port: u16,
    index_port: u16,
    shared: Arc<Shared>,
    serving: [JoinHandle<()>; 2],
}

impl StoodIn {
    pub async fn new(knowledge_base: KnowledgeBase) -> StoodIn {
        let shared = Arc::new(Shared {
            knowledge_base,
            seen: Mutex::new(Seen {
                done: Vec::new(),
                stream: None,
                smelter: None,
            }),
            open: watch::Sender::new(0),
        });
        let (port, gateway) = listening(&shared, answer).await;
        let (index_port, index) = listening(&shared, refuse_as_the_index).await;
        StoodIn {
            port,
            index_port,
            shared,
            serving: [gateway, index],
        }
    }

    pub fn gateway(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn issuer(&self) -> String {
        format!("http://127.0.0.1:{}{REALM}", self.port)
    }

    pub fn index_port(&self) -> u16 {
        self.index_port
    }

    /// Know the Smelter by its process, to tell it to stop.
    pub fn started(&self, smelter: u32) {
        self.shared.seen().smelter = Some(smelter);
    }

    /// What the Smelter did here, once every stream it opened is seen
    /// closed: a Smelter that has exited has closed every one.
    pub async fn done(&self) -> Vec<String> {
        closed(&self.shared).await;
        self.shared.seen().done.clone()
    }
}

impl Drop for StoodIn {
    fn drop(&mut self) {
        for serving in &self.serving {
            serving.abort();
        }
    }
}

/// Every stream opened, seen closed, or `CLOSES_WITHIN` passed.
async fn closed(shared: &Shared) {
    let mut open = shared.open.subscribe();
    let _ = tokio::time::timeout(CLOSES_WITHIN, open.wait_for(|open| *open == 0)).await;
}

/// A port of 127.0.0.1, each connection to it answered by `answering`.
async fn listening<F>(
    shared: &Arc<Shared>,
    answering: fn(TcpStream, Arc<Shared>) -> F,
) -> (u16, JoinHandle<()>)
where
    F: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("a port is taken");
    let port = listener.local_addr().expect("the port taken").port();
    let serving = tokio::spawn({
        let shared = shared.clone();
        async move {
            loop {
                let (connection, _) = listener.accept().await.expect("a connection");
                tokio::spawn(answering(connection, shared.clone()));
            }
        }
    });
    (port, serving)
}

struct Asked {
    method: String,
    path: String,
    body: Vec<u8>,
}

impl Asked {
    /// Whether this is a request of `route`.
    fn of(&self, route: &Route) -> bool {
        let method = match route.method {
            Method::Get => "GET",
            Method::Post => "POST",
        };
        self.method == method && self.path == route.path
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("a body of JSON")
    }
}

/// The request a connection opens with.
async fn asked(connection: &mut TcpStream) -> Asked {
    let mut read = Vec::new();
    let mut chunk = [0; 4096];
    let head_ends = loop {
        if let Some(at) = read.windows(4).position(|four| four == b"\r\n\r\n") {
            break at + 4;
        }
        let more = connection.read(&mut chunk).await.expect("a request");
        assert_ne!(more, 0, "the request ends before its head does");
        read.extend_from_slice(&chunk[..more]);
    };
    let head = String::from_utf8(read[..head_ends].to_vec()).expect("a head is ASCII");
    let mut lines = head.split("\r\n");
    let request_line = lines.next().expect("a request line");
    let [method, target, _] = request_line.split(' ').collect::<Vec<_>>()[..] else {
        panic!("no request line: {request_line}");
    };
    let headers: BTreeMap<String, String> = lines
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (name, value) = line.split_once(": ").expect("a header");
            (name.to_lowercase(), value.to_owned())
        })
        .collect();
    let length: usize = headers
        .get("content-length")
        .map_or(0, |length| length.parse().expect("a length"));
    let mut body = read[head_ends..].to_vec();
    while body.len() < length {
        let more = connection.read(&mut chunk).await.expect("a body");
        assert_ne!(more, 0, "the request ends before its body does");
        body.extend_from_slice(&chunk[..more]);
    }
    Asked {
        method: method.to_owned(),
        path: target.to_owned(),
        body,
    }
}

/// Answer with `status` and `body`, as `media`, and close the connection.
async fn answered(mut connection: TcpStream, status: u16, media: &str, body: &[u8]) {
    let reason = reqwest::StatusCode::from_u16(status)
        .expect("a status")
        .canonical_reason()
        .expect("a status with a phrase");
    let mut whole = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {media}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    whole.extend_from_slice(body);
    connection
        .write_all(&whole)
        .await
        .expect("the answer is written");
    // The asker may be gone already.
    let _ = connection.shutdown().await;
}

/// Answer a request of `route` with `status` and `answer`.
async fn answered_as(connection: TcpStream, route: &Route, status: u16, answer: Value) {
    let media = route.answers.expect("a route that answers");
    answered(connection, status, media, answer.to_string().as_bytes()).await;
}

/// A payload, as a frame carries it.
fn payload(written: Value) -> Map<String, Value> {
    match written {
        Value::Object(payload) => payload,
        other => panic!("a payload that is no object: {other}"),
    }
}

/// The issuer, the gateway and the knowledge base.
async fn answer(mut connection: TcpStream, shared: Arc<Shared>) {
    let asked = asked(&mut connection).await;
    let discovery = format!("{REALM}/.well-known/openid-configuration");
    let grant = format!("{REALM}/protocol/openid-connect/token");
    if asked.method == "GET" && asked.path == discovery {
        let port = connection.local_addr().expect("its address").port();
        let token_endpoint = format!("http://127.0.0.1:{port}{grant}");
        let said = json!({"token_endpoint": token_endpoint}).to_string();
        answered(connection, 200, "application/json", said.as_bytes()).await;
    } else if asked.method == "POST" && asked.path == grant {
        let said = json!({"access_token": ISSUED, "token_type": "Bearer", "expires_in": 300});
        answered(
            connection,
            200,
            "application/json",
            said.to_string().as_bytes(),
        )
        .await;
    } else if asked.of(&GET_CURRENT_USER) {
        shared.did("signed in".to_owned());
        // An agent's token carries no address, name or picture.
        let agent = UserResponse {
            did: UserId::try_from(AGENT.to_owned()).expect("a DID"),
            email: None,
            name: None,
            image: None,
            domain: shared.knowledge_base.domain.to_owned(),
        };
        let agent = serde_json::to_value(agent).expect("an answer is written");
        answered_as(connection, &GET_CURRENT_USER, 200, agent).await;
    } else if asked.of(&SUBSCRIBE_TO_BUS) {
        streamed(connection, &asked, shared).await;
    } else if asked.of(&EMIT_ON_BUS) {
        emitted(connection, &asked, shared).await;
    } else {
        panic!("nothing here answers {} {}", asked.method, asked.path);
    }
}

/// A stream, held open until the Smelter closes it: each frame sent on it
/// is written as § Wire framing states.
async fn streamed(mut connection: TcpStream, asked: &Asked, shared: Arc<Shared>) {
    let subscription: BusSubscribeRequest = read_as(asked.json())
        .unwrap_or_else(|fault| panic!("a subscription that is not its shape: {fault}"));
    let channels = subscription
        .global
        .expect("a stream names the channels it carries");
    let (frames, mut sent) = mpsc::unbounded_channel();
    {
        let mut seen = shared.seen();
        seen.done.push(format!("opened {}", channels.join(" ")));
        seen.stream = Some(frames);
    }
    shared.open.send_modify(|open| *open += 1);
    let media = SUBSCRIBE_TO_BUS.answers.expect("a stream's media");
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {media}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n"
    );
    connection
        .write_all(head.as_bytes())
        .await
        .expect("the stream's head is written");
    let mut read = [0; 512];
    loop {
        tokio::select! {
            frame = sent.recv() => {
                let frame: String = frame.expect("the stand-in holds the stream's sender");
                if connection.write_all(frame.as_bytes()).await.is_err() {
                    break;
                }
            }
            more = connection.read(&mut read) => match more {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            },
        }
    }
    {
        let mut seen = shared.seen();
        seen.done.push("closed".to_owned());
        seen.stream = None;
    }
    shared.open.send_modify(|open| *open -= 1);
}

/// An emit: a request the knowledge base answers on the stream that is
/// open, or that the gateway answers nothing answers while it is away.
async fn emitted(connection: TcpStream, asked: &Asked, shared: Arc<Shared>) {
    let emit: BusEmitRequest = read_as(asked.json())
        .unwrap_or_else(|fault| panic!("an emit that is not its shape: {fault}"));
    assert_eq!(emit.channel, BrowseKbRequested::NAME, "{emit:?}");
    let correlation_id = emit
        .correlation_id
        .expect("a request names its correlation id");
    let first = {
        let mut seen = shared.seen();
        seen.done.push(format!("asked {}", emit.channel));
        seen.done
            .iter()
            .filter(|done| done.starts_with("asked "))
            .count()
            == 1
    };
    let knowledge_base = &shared.knowledge_base;
    let (reply, said) = if knowledge_base.away {
        if first {
            told_to_stop(&shared).await;
        }
        let nobody: <Failed as Channel>::Payload = CommandError {
            code: Some(CommandErrorCode::PeerUnavailable),
            message: "nothing answers".to_owned(),
            details: None,
        };
        (Failed::NAME, serde_json::to_value(nobody))
    } else {
        let which: <Answered as Channel>::Payload = BrowseKbResult {
            response: KbDescription::new("Whatever it is called", knowledge_base.domain),
        };
        (Answered::NAME, serde_json::to_value(which))
    };
    let accepted = BusEmitAccepted {
        subscribers: Some(u64::from(!knowledge_base.away)),
    };
    let accepted = serde_json::to_value(accepted).expect("an answer is written");
    answered_as(connection, &EMIT_ON_BUS, 202, accepted).await;
    let frame = BusFrame {
        channel: reply.to_owned(),
        correlation_id: Some(correlation_id.clone()),
        payload: payload(said.expect("a payload is written")),
        scope: None,
    };
    // A reply's id, as § Event id and resumption writes it.
    let written = format!(
        "event: {}\nid: e-{reply}:{correlation_id}\ndata: {}\n\n",
        BusEventMessageEvent::BusEvent.as_str(),
        serde_json::to_string(&frame).expect("a frame is written")
    );
    if let Some(stream) = shared.seen().stream.as_ref() {
        // A stream closed meanwhile is told nothing.
        let _ = stream.send(written);
    }
}

/// SIGTERM to the Smelter, as a supervisor stops it.
async fn told_to_stop(shared: &Shared) {
    let smelter = shared
        .seen()
        .smelter
        .expect("the Smelter is known by its process before it asks");
    let told = tokio::process::Command::new("kill")
        .args(["-TERM", &smelter.to_string()])
        .status()
        .await
        .expect("kill runs");
    assert!(told.success(), "{told}");
}

/// The vector index: once every stream is seen closed, it refuses.
async fn refuse_as_the_index(mut connection: TcpStream, shared: Arc<Shared>) {
    asked(&mut connection).await;
    closed(&shared).await;
    shared.did("reached the vector index".to_owned());
    answered(connection, 503, "text/plain", b"stood in for, and refusing").await;
}
