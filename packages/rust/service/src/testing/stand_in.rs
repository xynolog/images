//! What a service that starts reaches before it follows anything, stood in
//! for over real HTTP/1.1: the issuer it signs in at, the gateway that names
//! its agent and holds its streams, the knowledge base that answers there
//! which it is, and the stores it reaches after: its graph database, its
//! vector index, or both.
//!
//! The gateway answers as `protocol/contract/TRANSPORT-HTTP.md` states it:
//! the agent's own account, and the two wire primitives, the stream written
//! as § Wire framing states. Its routes, what it is sent and what it answers
//! are the SDK's (`xynolog::gateway_http`, `xynolog::types`); the issuer's
//! are OIDC's. The knowledge base answers `browse:kb-requested` on the stream
//! that asked it, as the domain a test says. While it is away, the gateway
//! answers as it does where nothing answers, with the `peer-unavailable`
//! failure. While it is silent, it takes the request, and nothing answers it.
//!
//! The knowledge base holds nothing: its catalog is empty, and so is the list
//! of its record's streams, which the Archivist's own surface answers on the
//! gateway's port. A service whose store answers it follows that record, and
//! has nothing to take.
//!
//! It has no job to hand out, and answers each claim of one so, or as it is
//! told to (`StoodIn::refuse_claims_with`).
//!
//! `done` is what the service did there, in order: its sign-in, each stream
//! it opened by the channels it named, each request it asked, each stream it
//! closed, and each store reached.

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::process::Output;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use xynolog::archivist_http::LIST_STREAMS;
use xynolog::channels::{
    BrowseConversationsRequested, BrowseKbRequested, BrowseResourcesRequested, Channel, JobClaim,
    Request,
};
use xynolog::gateway_http::{EMIT_ON_BUS, GET_CURRENT_USER, Method, Route, SUBSCRIBE_TO_BUS};
use xynolog::identity::kb_did;
use xynolog::read_as;
use xynolog::types::{
    ArchivistStreamsResponse, BrowseConversationsRequest, BrowseConversationsResult,
    BrowseKbResult, BrowseResourcesRequest, BrowseResourcesResult, BusEmitAccepted, BusEmitRequest,
    BusEventMessageEvent, BusFrame, BusSubscribeRequest, CommandError, CommandErrorCode,
    KbDescription, ListConversationsResponse, ListResourcesResponse, UserId, UserResponse,
};

use super::process::{exited, tell_to_stop};

/// The channel the knowledge base answers which it is on.
type Answered = <BrowseKbRequested as Request>::Result;
/// The channel a failure to answer which it is comes on.
type Failed = <BrowseKbRequested as Request>::Failure;
/// The channel a page of the catalog comes on.
type Listed = <BrowseResourcesRequested as Request>::Result;
/// The channel a page of the list of conversations comes on.
type Conversations = <BrowseConversationsRequested as Request>::Result;
/// The channel a claim that is handed no job is answered on.
type Unclaimed = <JobClaim as Request>::Failure;

/// The path of the issuer's realm at the stand-in.
const REALM: &str = "/realms/xynolog";

/// The token the issuer grants: opaque, so nothing schedules its renewal.
const ISSUED: &str = "issued";

/// How long what a service asks for is waited for.
const ASKED_FOR_WITHIN: Duration = Duration::from_secs(20);

/// How long a stream's close is waited for: see `StoodIn`.
const CLOSES_WITHIN: Duration = Duration::from_secs(10);

/// The knowledge base at the gateway, as a test says it answers which it is.
pub struct KnowledgeBase {
    domain: &'static str,
    answering: Answering,
}

#[derive(PartialEq, Eq)]
enum Answering {
    AsItself,
    Away,
    Silent,
}

impl KnowledgeBase {
    /// One that answers as the knowledge base of `domain`.
    pub fn as_domain(domain: &'static str) -> KnowledgeBase {
        KnowledgeBase {
            domain,
            answering: Answering::AsItself,
        }
    }

    /// One nothing answers for yet. A service that asks it is told to stop,
    /// as a supervisor tells it, the first time it asks.
    pub fn away(domain: &'static str) -> KnowledgeBase {
        KnowledgeBase {
            domain,
            answering: Answering::Away,
        }
    }

    /// One that takes a request and never answers it. A service that asks it
    /// is told to stop the first time it asks, as at one that is away.
    pub fn silent(domain: &'static str) -> KnowledgeBase {
        KnowledgeBase {
            domain,
            answering: Answering::Silent,
        }
    }
}

/// What a service reaches once its knowledge base is the one its document
/// names, and the one answer it gives whatever it is asked.
pub struct Store {
    /// What it is, as `done` says it was reached.
    pub named: &'static str,
    pub status: u16,
    pub media: &'static str,
    pub body: &'static str,
}

impl Store {
    /// One that refuses whoever reaches it: what a service does after it
    /// has reached its store is then not the test's.
    pub const fn refusing(named: &'static str) -> Store {
        Store {
            named,
            status: 503,
            media: "text/plain",
            body: "stood in for, and refusing",
        }
    }
}

struct Seen {
    done: Vec<String>,
    /// The stream that is open, as what is written on it.
    stream: Option<mpsc::UnboundedSender<String>>,
    /// The service's process, once it is started.
    process: Option<u32>,
    /// What each claim is answered with.
    claims_refused_with: CommandErrorCode,
    /// How many of the next sign-ins the issuer is down for.
    sign_ins_down: usize,
}

struct Shared {
    /// The service, by its one word.
    service: &'static str,
    knowledge_base: KnowledgeBase,
    seen: Mutex<Seen>,
    /// How many streams are open.
    open: watch::Sender<usize>,
    /// The stream that is held: see `StoodIn::hold_the_stream_naming`.
    held: watch::Sender<Option<Held>>,
}

/// A stream that is asked for and not opened.
#[derive(Clone, Copy)]
struct Held {
    /// A channel the stream names, by which it is known.
    naming: &'static str,
    /// Whether it was asked for.
    asked_for: bool,
}

impl Shared {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().expect("no stand-in panics holding it")
    }

    fn did(&self, what: String) {
        self.seen().done.push(what);
    }

    /// Whether the issuer is down for the sign-in that asks it, which is one
    /// of those it is down for.
    fn issuer_is_down(&self) -> bool {
        let left = &mut self.seen().sign_ins_down;
        let down = *left > 0;
        *left = left.saturating_sub(1);
        down
    }
}

/// The issuer, the gateway, the knowledge base and its Archivist on one
/// port, and each store on one of its own.
///
/// A stream's close and what a service does next travel on two connections,
/// and the first sent can be the second seen. So a store says nothing the
/// first time it is asked, and a stream asked for is not opened, until every
/// stream opened is seen closed, or `CLOSES_WITHIN` passes. A service that
/// closed its stream before it reached its store, or opened its next, has had
/// it seen closed by then; one that would close it only after closes it after.
pub struct StoodIn {
    port: u16,
    store_port: u16,
    shared: Arc<Shared>,
    serving: Vec<JoinHandle<()>>,
}

impl StoodIn {
    /// What `service`, by its one word, is started against.
    pub async fn new(
        service: &'static str,
        knowledge_base: KnowledgeBase,
        store: Store,
    ) -> StoodIn {
        let shared = Arc::new(Shared {
            service,
            knowledge_base,
            seen: Mutex::new(Seen {
                done: Vec::new(),
                stream: None,
                process: None,
                claims_refused_with: CommandErrorCode::NonePending,
                sign_ins_down: 0,
            }),
            open: watch::Sender::new(0),
            held: watch::Sender::new(None),
        });
        let (port, gateway) = listening({
            let shared = shared.clone();
            move |connection| answer(connection, shared.clone())
        })
        .await;
        let (store_port, store) = standing_in_for(store, &shared).await;
        StoodIn {
            port,
            store_port,
            shared,
            serving: vec![gateway, store],
        }
    }

    /// Stand in for `store` too, and answer the port it is at.
    pub async fn beside(&mut self, store: Store) -> u16 {
        let (port, store) = standing_in_for(store, &self.shared).await;
        self.serving.push(store);
        port
    }

    /// Have the stream that names `channel` asked for and never opened.
    pub fn hold_the_stream_naming(&self, channel: &'static str) {
        self.shared.held.send_replace(Some(Held {
            naming: channel,
            asked_for: false,
        }));
    }

    /// Return once the stream that is held is asked for.
    pub async fn held_stream_asked_for(&self) {
        let mut held = self.shared.held.subscribe();
        let asked_for = held.wait_for(|held| held.is_some_and(|held| held.asked_for));
        tokio::time::timeout(ASKED_FOR_WITHIN, asked_for)
            .await
            .expect("it is asked for within the time given")
            .expect("the stand-in holds the sender");
    }

    /// Return once the service has asked the knowledge base `request`.
    pub async fn asked_for(&self, request: &str) {
        let asked = format!("asked {request}");
        tokio::time::timeout(ASKED_FOR_WITHIN, async {
            while !self.shared.seen().done.contains(&asked) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("it is asked within the time given");
    }

    /// Answer each claim of a job with `code` from now on.
    pub fn refuse_claims_with(&self, code: CommandErrorCode) {
        self.shared.seen().claims_refused_with = code;
    }

    /// Have the issuer down for the next `times` it is signed in at.
    pub fn have_the_issuer_down(&self, times: usize) {
        self.shared.seen().sign_ins_down = times;
    }

    pub fn gateway(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn issuer(&self) -> String {
        format!("http://127.0.0.1:{}{REALM}", self.port)
    }

    /// The port the Archivist's own surface answers on: the gateway's.
    pub fn archivist_port(&self) -> u16 {
        self.port
    }

    pub fn store_port(&self) -> u16 {
        self.store_port
    }

    /// `service`, started, and known by its process, to be told to stop.
    pub fn start(&self, mut service: Command) -> Child {
        let running = service.spawn().expect("it is started");
        self.shared.seen().process = running.id();
        running
    }

    /// `service`, started, and what it wrote and how it exited, once it has.
    pub async fn ended(&self, service: Command) -> Output {
        exited(self.start(service).wait_with_output()).await
    }

    /// What the service did here, once every stream it opened is seen
    /// closed: a service that has exited has closed every one.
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

/// `store`, stood in for at a port of its own.
async fn standing_in_for(store: Store, shared: &Arc<Shared>) -> (u16, JoinHandle<()>) {
    let store = Arc::new(Standing {
        store,
        reached: AtomicBool::new(false),
        shared: shared.clone(),
    });
    listening(move |connection| answer_as_the_store(connection, store.clone())).await
}

/// A port of 127.0.0.1, each connection to it answered by `answering`.
async fn listening<F>(answering: impl Fn(TcpStream) -> F + Send + 'static) -> (u16, JoinHandle<()>)
where
    F: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("a port is taken");
    let port = listener.local_addr().expect("the port taken").port();
    let serving = tokio::spawn(async move {
        loop {
            let (connection, _) = listener.accept().await.expect("a connection");
            tokio::spawn(answering(connection));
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
            Method::Put => "PUT",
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
    // An asker told to stop may be gone already.
    if connection.write_all(&whole).await.is_ok() {
        let _ = connection.shutdown().await;
    }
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
    } else if asked.method == "POST" && asked.path == grant && shared.issuer_is_down() {
        answered(connection, 503, "text/plain", b"the issuer is down").await;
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
        let domain = shared.knowledge_base.domain;
        let kb = kb_did(domain).expect("the domain of a knowledge base");
        let named = format!("xynolog-{}", shared.service);
        let did = format!("{kb}:agents:{named}");
        // An agent's token carries the name its issuer gives it, and no address or picture.
        let agent = UserResponse {
            did: UserId::try_from(did).expect("a DID"),
            email: None,
            name: Some(named),
            image: None,
            domain: domain.to_owned(),
        };
        let agent = serde_json::to_value(agent).expect("an answer is written");
        answered_as(connection, &GET_CURRENT_USER, 200, agent).await;
    } else if asked.of(&SUBSCRIBE_TO_BUS) {
        streamed(connection, &asked, shared).await;
    } else if asked.of(&EMIT_ON_BUS) {
        emitted(connection, &asked, shared).await;
    } else if asked.method == "GET" && asked.path == LIST_STREAMS.path {
        let none = ArchivistStreamsResponse {
            streams: Vec::new(),
        };
        let none = serde_json::to_vec(&none).expect("an answer is written");
        answered(connection, 200, "application/json", &none).await;
    } else {
        panic!("nothing here answers {} {}", asked.method, asked.path);
    }
}

/// Whether the stream of `channels` is the one that is held, which is noted
/// as asked for.
fn held(channels: &[String], shared: &Shared) -> bool {
    shared.held.send_if_modified(|held| {
        let names = |held: &&mut Held| channels.iter().any(|channel| channel == held.naming);
        let held = held.as_mut().filter(names);
        held.map(|held| held.asked_for = true).is_some()
    })
}

/// A stream, held open until the service closes it: each frame sent on it
/// is written as § Wire framing states.
async fn streamed(mut connection: TcpStream, asked: &Asked, shared: Arc<Shared>) {
    let subscription: BusSubscribeRequest = read_as(asked.json())
        .unwrap_or_else(|fault| panic!("a subscription that is not its shape: {fault}"));
    let channels = subscription
        .global
        .expect("a stream names the channels it carries");
    closed(&shared).await;
    let (frames, mut sent) = mpsc::unbounded_channel();
    {
        let mut seen = shared.seen();
        seen.done.push(format!("opened {}", channels.join(" ")));
        seen.stream = Some(frames.clone());
    }
    shared.open.send_modify(|open| *open += 1);
    if held(&channels, &shared) {
        std::future::pending::<()>().await;
    }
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
        // A service that opened its next before it closed this one has the next as the one that is open.
        seen.stream.take_if(|open| open.same_channel(&frames));
    }
    shared.open.send_modify(|open| *open -= 1);
}

/// An emit: a request the knowledge base answers on the stream that is open,
/// or that the gateway answers nothing answers while it is away.
async fn emitted(connection: TcpStream, asked: &Asked, shared: Arc<Shared>) {
    let emit: BusEmitRequest = read_as(asked.json())
        .unwrap_or_else(|fault| panic!("an emit that is not its shape: {fault}"));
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
    let away = knowledge_base.answering == Answering::Away;
    let accepted = BusEmitAccepted {
        subscribers: Some(u64::from(!away)),
    };
    let accepted = serde_json::to_value(accepted).expect("an answer is written");
    if first && knowledge_base.answering != Answering::AsItself {
        let process = shared.seen().process;
        tell_to_stop(process.expect("the service is known by its process before it asks")).await;
    }
    if knowledge_base.answering == Answering::Silent {
        answered_as(connection, &EMIT_ON_BUS, 202, accepted).await;
        return;
    }
    let (reply, said) = if away {
        let nobody: <Failed as Channel>::Payload = CommandError {
            code: Some(CommandErrorCode::PeerUnavailable),
            message: "nothing answers".to_owned(),
            details: None,
        };
        (Failed::NAME, serde_json::to_value(nobody))
    } else if emit.channel == BrowseKbRequested::NAME {
        let which: <Answered as Channel>::Payload = BrowseKbResult {
            response: KbDescription::new("Whatever it is called", knowledge_base.domain),
        };
        (Answered::NAME, serde_json::to_value(which))
    } else if emit.channel == BrowseResourcesRequested::NAME {
        let page: BrowseResourcesRequest = read_as(Value::Object(emit.payload))
            .unwrap_or_else(|fault| panic!("a page asked for that is not its shape: {fault}"));
        let none: <Listed as Channel>::Payload = BrowseResourcesResult {
            response: ListResourcesResponse {
                resources: Vec::new(),
                total: 0,
                offset: page.offset.expect("a page starts somewhere"),
                limit: page.limit.expect("a page has an end"),
            },
        };
        (Listed::NAME, serde_json::to_value(none))
    } else if emit.channel == BrowseConversationsRequested::NAME {
        let page: BrowseConversationsRequest = read_as(Value::Object(emit.payload))
            .unwrap_or_else(|fault| panic!("a page asked for that is not its shape: {fault}"));
        let none: <Conversations as Channel>::Payload = BrowseConversationsResult {
            response: ListConversationsResponse {
                conversations: Vec::new(),
                total: 0,
                offset: page.offset.expect("a page starts somewhere"),
                limit: u64::from(page.limit.expect("a page has an end")),
            },
        };
        (Conversations::NAME, serde_json::to_value(none))
    } else if emit.channel == JobClaim::NAME {
        let none: <Unclaimed as Channel>::Payload = CommandError {
            code: Some(shared.seen().claims_refused_with),
            message: "no job is handed out".to_owned(),
            details: None,
        };
        (Unclaimed::NAME, serde_json::to_value(none))
    } else {
        panic!("nothing here answers {}", emit.channel);
    };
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

/// A store that is stood in for.
struct Standing {
    store: Store,
    /// Whether it was asked anything yet.
    reached: AtomicBool,
    shared: Arc<Shared>,
}

/// A store: the first time it is asked, it is reached once every stream is
/// seen closed.
async fn answer_as_the_store(mut connection: TcpStream, standing: Arc<Standing>) {
    asked(&mut connection).await;
    let Standing {
        store,
        reached,
        shared,
    } = &*standing;
    if !reached.swap(true, Ordering::SeqCst) {
        closed(shared).await;
        shared.did(format!("reached the {}", store.named));
    }
    answered(connection, store.status, store.media, store.body.as_bytes()).await;
}
