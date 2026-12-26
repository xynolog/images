//! A resource's bytes and its annotations, read from an Archivist a test
//! plays over real HTTP.
//!
//! The Archivist's content route is protocol/specs/src/archivist/openapi.json's:
//! the bytes as they are stored, under the content type the record stores, or
//! a 404 that says which half of the lookup failed. Here is what the reader
//! asks, what it hands over of each answer, and that whatever keeps the bytes
//! from being read is a `ContentUnread` that says what it was, and names the
//! service that could not sign in by the word the service handed in. A
//! resource's annotations are read the same way, from its annotations route,
//! and whatever keeps them from being read is an `AnnotationsUnread`. So is
//! the record, by position: every stream with the sequence number of its last
//! event, and one answer's worth of a stream's events after a sequence number.
//! Whatever keeps it from being read is a `RecordUnread`.

#[path = "support/logs.rs"]
mod logs;
#[path = "support/record.rs"]
mod record;

use logs::log_of_resource;
use record::stored;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use xynolog::archivist_http::{
    ArchivistRoute, GET_CONVERSATION_EVENTS, GET_PRINCIPAL_EVENTS, GET_RESOURCE_EVENTS,
    GET_VOCABULARY_EVENTS,
};
use xynolog::protocol_data::archivist_openapi;
use xynolog::read_as;
use xynolog::types::{ConversationId, GetAnnotationsResponse, PrincipalDid, ResourceId};
use xynolog_core::streams::StreamName;
use xynolog_http_transport::service_account::SignInError;
use xynolog_service::archivist::{AnnotationReads, Archivist, Authorizes};
use xynolog_service::content::{Content, ContentReads};
use xynolog_service::follower::Record;

const TOKEN: &str = "Bearer the-services-own-token";
/// The word of the service that reads, where a test does not say another.
const SERVICE: &str = "smelter";

fn resource() -> ResourceId {
    ResourceId::new("res-1").expect("a resource's id")
}

/// What the played Archivist answers a request with.
struct Said {
    status: u16,
    headers: Vec<(&'static str, &'static str)>,
    body: Vec<u8>,
    /// Close the connection without a word.
    hang_up: bool,
}

impl Said {
    fn ok(headers: Vec<(&'static str, &'static str)>, body: &[u8]) -> Said {
        Said {
            status: 200,
            headers,
            body: body.to_vec(),
            hang_up: false,
        }
    }

    fn failing(status: u16) -> Said {
        Said {
            status,
            ..Said::ok(vec![], b"")
        }
    }

    fn hanging_up() -> Said {
        Said {
            hang_up: true,
            ..Said::ok(vec![], b"")
        }
    }
}

/// One request, as it arrived.
#[derive(Debug, Clone)]
struct Asked {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
}

/// Enough of HTTP/1.1 to answer one request for each connection, as a test
/// said to, and to keep what it was asked.
struct PlayedArchivist {
    port: u16,
    asked: Arc<Mutex<Vec<Asked>>>,
    serving: JoinHandle<()>,
}

impl PlayedArchivist {
    async fn new(says: Said) -> PlayedArchivist {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a port is taken");
        let port = listener.local_addr().expect("the port taken").port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let says = Arc::new(says);
        let serving = tokio::spawn({
            let asked = asked.clone();
            async move {
                loop {
                    let (connection, _) = listener.accept().await.expect("a connection");
                    tokio::spawn(answer(connection, says.clone(), asked.clone()));
                }
            }
        });
        PlayedArchivist {
            port,
            asked,
            serving,
        }
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked
            .lock()
            .expect("no test panics holding it")
            .clone()
    }
}

impl Drop for PlayedArchivist {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

async fn answer(mut connection: TcpStream, says: Arc<Said>, asked: Arc<Mutex<Vec<Asked>>>) {
    let mut head = Vec::new();
    let mut chunk = [0; 1024];
    while !head.windows(4).any(|four| four == b"\r\n\r\n") {
        let more = connection.read(&mut chunk).await.expect("a request");
        assert_ne!(more, 0, "the request ends before its head does");
        head.extend_from_slice(&chunk[..more]);
    }
    let head = String::from_utf8(head).expect("a head is ASCII");
    let mut lines = head.split("\r\n");
    let request_line = lines.next().expect("a request line");
    let [method, path, _] = request_line.split(' ').collect::<Vec<_>>()[..] else {
        panic!("no request line: {request_line}");
    };
    let headers = lines
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (name, value) = line.split_once(": ").expect("a header");
            (name.to_lowercase(), value.to_owned())
        })
        .collect();
    asked
        .lock()
        .expect("no test panics holding it")
        .push(Asked {
            method: method.to_owned(),
            path: path.to_owned(),
            headers,
        });
    if !says.hang_up {
        let status = StatusCode::from_u16(says.status).expect("a status");
        let mut lines = vec![format!(
            "HTTP/1.1 {} {}",
            says.status,
            status.canonical_reason().expect("a status with a phrase")
        )];
        lines.extend(
            says.headers
                .iter()
                .map(|(name, value)| format!("{name}: {value}")),
        );
        lines.push(format!("Content-Length: {}", says.body.len()));
        lines.push("Connection: close".to_owned());
        lines.push(String::new());
        lines.push(String::new());
        let mut whole = lines.join("\r\n").into_bytes();
        whole.extend_from_slice(&says.body);
        connection
            .write_all(&whole)
            .await
            .expect("the answer is written");
    }
    // The reader may be gone already.
    let _ = connection.shutdown().await;
}

/// An account that signs in as a test said: with `TOKEN`, or not at all.
struct Account {
    refused: Option<&'static str>,
    asked: Arc<AtomicUsize>,
}

impl Account {
    fn signing_in() -> Account {
        Account {
            refused: None,
            asked: Arc::default(),
        }
    }

    fn refused(message: &'static str) -> Account {
        Account {
            refused: Some(message),
            asked: Arc::default(),
        }
    }
}

impl Authorizes for Account {
    async fn authorization(&self) -> Result<String, SignInError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        match self.refused {
            Some(message) => Err(SignInError::Refused {
                status: 401,
                message: message.to_owned(),
            }),
            None => Ok(TOKEN.to_owned()),
        }
    }
}

fn reader(service: &str, port: u16, account: Account) -> Archivist<Account> {
    // As a service's binary does before it makes any client. Already
    // installed by another test of this process: one is enough.
    let _ = rustls::crypto::ring::default_provider().install_default();
    Archivist::new(service, "127.0.0.1", port, account).expect("an HTTP client")
}

/// What the reader hands over of one answer, and the Archivist that gave it.
async fn read_of(says: Said, account: Account) -> (Result<Content, String>, PlayedArchivist) {
    let archivist = PlayedArchivist::new(says).await;
    let content = reader(SERVICE, archivist.port, account);
    let read = content
        .read(&resource())
        .await
        .map_err(|unread| unread.to_string());
    (read, archivist)
}

/// What the reader says of an answer that gives it no bytes.
async fn unread(says: Said) -> String {
    read_of(says, Account::signing_in())
        .await
        .0
        .expect_err("no bytes are read")
}

/// An Archivist's 404 that says which half of the lookup failed.
fn not_found(code: &str) -> Said {
    Said {
        status: 404,
        ..answered(json!({"error": "Not found", "code": code}))
    }
}

/// The Archivist's answer of `body`, as JSON.
fn answered(body: Value) -> Said {
    Said::ok(
        vec![("Content-Type", "application/json")],
        &serde_json::to_vec(&body).expect("JSON"),
    )
}

#[tokio::test]
async fn the_bytes_are_asked_for_by_the_resource_s_id_as_the_account_it_was_handed() {
    let account = Account::signing_in();
    let signed_in = account.asked.clone();
    let (read, archivist) = read_of(
        Said::ok(vec![("Content-Type", "text/plain")], b"Keokuk"),
        account,
    )
    .await;
    read.expect("the bytes are read");
    let [asked] = &archivist.asked()[..] else {
        panic!("one request: {:?}", archivist.asked());
    };
    assert_eq!(
        (asked.method.as_str(), asked.path.as_str()),
        ("GET", "/resources/res-1/content")
    );
    assert_eq!(asked.headers["authorization"], TOKEN);
    // The account is asked for its token at each read: it is the account's to keep and to renew.
    assert_eq!(signed_in.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_bytes_are_handed_over_as_they_were_served_with_the_content_type_whole() {
    // Bytes that are no text in any charset, and a content type that states one: neither is read here.
    let served: Vec<u8> = (0..=255u8).cycle().take(256 * 3).collect();
    let (read, _) = read_of(
        Said::ok(
            vec![("Content-Type", "text/plain; charset=iso-8859-1")],
            &served,
        ),
        Account::signing_in(),
    )
    .await;
    assert_eq!(
        read,
        Ok(Content {
            data: served,
            content_type: "text/plain; charset=iso-8859-1".to_owned()
        })
    );
}

#[tokio::test]
async fn a_resource_of_no_bytes_is_read_as_no_bytes() {
    let (read, _) = read_of(
        Said::ok(vec![("Content-Type", "application/pdf")], b""),
        Account::signing_in(),
    )
    .await;
    assert_eq!(
        read,
        Ok(Content {
            data: vec![],
            content_type: "application/pdf".to_owned()
        })
    );
}

#[tokio::test]
async fn a_404_is_unread_and_says_which_half_of_the_lookup_failed() {
    for (code, which) in [
        ("resource", "the record holds no such resource"),
        (
            "representation",
            "the record holds the resource and not its bytes",
        ),
    ] {
        assert_eq!(
            unread(not_found(code)).await,
            format!("the Archivist has no bytes for res-1: {which}")
        );
    }
}

#[tokio::test]
async fn a_404_that_does_not_say_which_half_failed_is_unread_and_says_so() {
    let untold =
        "the Archivist answered 404, and did not say whether the resource or its bytes are missing";
    for said in [
        Said::failing(404),
        not_found("nothing-the-schema-names"),
        Said {
            status: 404,
            ..Said::ok(vec![], b"<html>")
        },
    ] {
        assert_eq!(
            unread(said).await,
            format!("the Archivist has no bytes for res-1: {untold}")
        );
    }
}

#[tokio::test]
async fn any_other_failing_status_is_unread_and_states_the_status() {
    for status in [401, 500, 503] {
        let failed = Said {
            status,
            ..answered(json!({"error": "it could not be read"}))
        };
        assert_eq!(
            unread(failed).await,
            format!("the Archivist answered {status} for the bytes of res-1")
        );
    }
}

#[tokio::test]
async fn bytes_served_under_no_content_type_are_unread() {
    // What the bytes are is the record's to say. Nothing is supposed of bytes that come with no type.
    assert_eq!(
        unread(Said::ok(vec![], b"Keokuk")).await,
        "the Archivist stated no content type for the bytes of res-1"
    );
}

#[tokio::test]
async fn an_archivist_that_hangs_up_or_is_not_there_is_unread() {
    let said = unread(Said::hanging_up()).await;
    assert!(
        said.starts_with("the Archivist did not answer for the bytes of res-1: "),
        "{said}"
    );
    // Nothing listens at this port.
    let content = reader(SERVICE, 1, Account::signing_in());
    let said = content
        .read(&resource())
        .await
        .expect_err("nothing answers")
        .to_string();
    assert!(
        said.starts_with("the Archivist did not answer for the bytes of res-1: "),
        "{said}"
    );
}

#[tokio::test]
async fn an_account_that_cannot_sign_in_is_unread_names_the_service_and_the_archivist_is_asked_nothing()
 {
    for (service, refusal) in [
        (
            "smelter",
            "Client-credentials grant for xynolog-smelter failed (HTTP 401)",
        ),
        (
            "librarian",
            "Client-credentials grant for xynolog-librarian failed (HTTP 401)",
        ),
    ] {
        let archivist = PlayedArchivist::new(Said::ok(vec![], b"")).await;
        let content = reader(service, archivist.port, Account::refused(refusal));
        let said = content
            .read(&resource())
            .await
            .expect_err("no bytes are read")
            .to_string();
        assert!(
            said.starts_with(&format!(
                "the bytes of res-1 were not asked for: the {service} could not sign in "
            )),
            "{said}"
        );
        assert!(said.contains(refusal), "{said}");
        assert!(archivist.asked().is_empty());
    }
}

/// What the reader hands over of one answer to a read of annotations, and
/// the Archivist that gave it.
async fn annotations_of(says: Said) -> (Result<GetAnnotationsResponse, String>, PlayedArchivist) {
    let archivist = PlayedArchivist::new(says).await;
    let content = reader(SERVICE, archivist.port, Account::signing_in());
    let read = content
        .read_annotations(&resource())
        .await
        .map_err(|unread| unread.to_string());
    (read, archivist)
}

/// What the reader says of an answer that gives it no annotations.
async fn annotations_unread(says: Said) -> String {
    annotations_of(says)
        .await
        .0
        .expect_err("no annotations are read")
}

fn annotations() -> Value {
    json!({
        "annotations": [
            {
                "@context": "http://www.w3.org/ns/anno.jsonld",
                "type": "Annotation",
                "id": "ann-1",
                "motivation": "highlighting",
                "target": {"source": "res-1"},
                "created": "2026-01-01T00:00:00.000Z",
            }
        ],
        "total": 1,
    })
}

#[tokio::test]
async fn the_annotations_are_asked_for_by_the_resource_s_id_as_the_account_and_handed_over_as_answered()
 {
    let (listed, archivist) = annotations_of(answered(annotations())).await;
    let [asked] = &archivist.asked()[..] else {
        panic!("one request: {:?}", archivist.asked());
    };
    assert_eq!(
        (asked.method.as_str(), asked.path.as_str()),
        ("GET", "/resources/res-1/annotations")
    );
    assert_eq!(asked.headers["authorization"], TOKEN);
    assert_eq!(
        listed,
        Ok(read_as::<GetAnnotationsResponse>(annotations()).expect("a list of annotations"))
    );
}

#[tokio::test]
async fn annotations_of_a_resource_the_record_does_not_hold_are_unread() {
    let said = annotations_unread(Said {
        status: 404,
        ..answered(json!({"error": "Resource not found"}))
    })
    .await;
    assert_eq!(
        said,
        "the Archivist has no annotations of res-1: the record holds no such resource"
    );
}

#[tokio::test]
async fn annotations_answered_with_any_other_failing_status_are_unread_and_state_the_status() {
    for status in [401, 500, 503] {
        assert_eq!(
            annotations_unread(Said::failing(status)).await,
            format!("the Archivist answered {status} for the annotations of res-1")
        );
    }
}

#[tokio::test]
async fn an_answer_that_is_no_list_of_annotations_is_unread() {
    let said = annotations_unread(answered(json!({"total": 1}))).await;
    assert!(
        said.starts_with(
            "the Archivist's answer for the annotations of res-1 is no list of annotations: "
        ),
        "{said}"
    );
}

/// What the reader hands over of one answer to a listing of the streams, and
/// the Archivist that gave it.
async fn logs_of(says: Said) -> (Result<BTreeMap<StreamName, u64>, String>, PlayedArchivist) {
    let archivist = PlayedArchivist::new(says).await;
    let record = reader(SERVICE, archivist.port, Account::signing_in());
    let logs = record.logs().await.map_err(|unread| unread.to_string());
    (logs, archivist)
}

/// What the reader hands over of one answer to a read of a log after
/// `sequence`, and the Archivist that gave it.
async fn after_of(
    says: Said,
    log: &StreamName,
    sequence: u64,
) -> (Result<Vec<Value>, String>, PlayedArchivist) {
    let archivist = PlayedArchivist::new(says).await;
    let record = reader(SERVICE, archivist.port, Account::signing_in());
    let events = record
        .after(log, sequence)
        .await
        .map(|events| {
            events
                .iter()
                .map(|event| serde_json::to_value(event).expect("an event is JSON"))
                .collect()
        })
        .map_err(|unread| unread.to_string());
    (events, archivist)
}

#[tokio::test]
async fn the_streams_are_asked_for_as_the_account_and_each_handed_over_with_its_last_sequence() {
    let streams = json!({"streams": [
        {"name": "resources/res-1", "lastSequence": 3},
        {"name": "vocabulary", "lastSequence": 7},
        {"name": format!("principals/{ADA}"), "lastSequence": 1},
        {"name": "conversations/c-1", "lastSequence": 4},
    ]});
    let (logs, archivist) = logs_of(answered(streams)).await;
    let [asked] = &archivist.asked()[..] else {
        panic!("one request: {:?}", archivist.asked());
    };
    assert_eq!(
        (asked.method.as_str(), asked.path.as_str()),
        ("GET", "/events")
    );
    assert_eq!(asked.headers["authorization"], TOKEN);
    assert_eq!(
        logs,
        Ok(BTreeMap::from([
            (log_of_resource("res-1"), 3),
            (StreamName::Vocabulary, 7),
            (ada(), 1),
            (c_1(), 4),
        ]))
    );
}

fn c_1() -> StreamName {
    StreamName::Conversation(ConversationId::new("c-1").expect("a conversation's id"))
}

const ADA: &str = "did:web:example.org:users:ada%40example.org";

fn ada() -> StreamName {
    StreamName::Principal(PrincipalDid::new(ADA).expect("a principal's DID"))
}

/// The query a log is read from a sequence number with, as the Archivist's
/// document names it: the one query parameter of `route`, which reads a log.
fn from_sequence(route: ArchivistRoute) -> String {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let document = archivist_openapi(&protocol).expect("the Archivist's document is read");
    let file = document["paths"][route.path]["$ref"]
        .as_str()
        .expect("the route's file");
    let route: Value = serde_json::from_str(
        &std::fs::read_to_string(protocol.join("specs/src/archivist").join(file))
            .expect("the route's file is read"),
    )
    .expect("the route's file is JSON");
    let parameters = route["get"]["parameters"]
        .as_array()
        .expect("the route's parameters");
    let queried: Vec<&str> = parameters
        .iter()
        .filter(|parameter| parameter["in"] == "query")
        .map(|parameter| parameter["name"].as_str().expect("a parameter's name"))
        .collect();
    let [name] = queried[..] else {
        panic!("the route that reads a log has one query parameter: {queried:?}");
    };
    name.to_owned()
}

#[tokio::test]
async fn a_log_is_read_from_the_sequence_after_the_one_given_and_one_answer_is_handed_over() {
    // A DID is one segment of the path, its own percent signs encoded again.
    let of_ada = "/events/principals/did%3Aweb%3Aexample.org%3Ausers%3Aada%2540example.org";
    for (log, path, route) in [
        (
            log_of_resource("res-1"),
            "/events/resources/res-1",
            GET_RESOURCE_EVENTS,
        ),
        (
            StreamName::Vocabulary,
            "/events/vocabulary",
            GET_VOCABULARY_EVENTS,
        ),
        (ada(), of_ada, GET_PRINCIPAL_EVENTS),
        (c_1(), "/events/conversations/c-1", GET_CONVERSATION_EVENTS),
    ] {
        let page = vec![
            serde_json::to_value(stored(&log, 4, "mark:archived")).expect("JSON"),
            serde_json::to_value(stored(&log, 5, "mark:archived")).expect("JSON"),
        ];
        let answer = json!({"events": page, "lastSequence": 9});
        let (events, archivist) = after_of(answered(answer), &log, 3).await;
        let [asked] = &archivist.asked()[..] else {
            panic!("one request: {:?}", archivist.asked());
        };
        assert_eq!(
            (asked.method.as_str(), asked.path.as_str()),
            ("GET", format!("{path}?{}=4", from_sequence(route)).as_str())
        );
        assert_eq!(asked.headers["authorization"], TOKEN);
        assert_eq!(events, Ok(page));
    }
}

#[tokio::test]
async fn a_log_with_none_after_the_sequence_is_read_as_none() {
    let (events, _) = after_of(
        answered(json!({"events": [], "lastSequence": 3})),
        &log_of_resource("res-1"),
        3,
    )
    .await;
    assert_eq!(events, Ok(vec![]));
}

#[tokio::test]
async fn the_record_answered_with_a_failing_status_is_unread_and_states_the_status() {
    for status in [401, 404, 500, 503] {
        let failing = || Said {
            status,
            ..answered(json!({"error": "it could not be read"}))
        };
        assert_eq!(
            logs_of(failing()).await.0,
            Err(format!(
                "the Archivist answered {status} for the streams of the record"
            ))
        );
        assert_eq!(
            after_of(failing(), &log_of_resource("res-1"), 0).await.0,
            Err(format!(
                "the Archivist answered {status} for the events of resources/res-1"
            ))
        );
    }
}

#[tokio::test]
async fn an_answer_that_is_no_listing_or_no_page_is_unread() {
    let listing = logs_of(answered(json!({"logs": []})))
        .await
        .0
        .expect_err("no listing");
    assert!(
        listing.starts_with(
            "the Archivist's answer for the streams of the record is no list of streams: "
        ),
        "{listing}"
    );
    let unnamed = json!({"streams": [{"name": "res-1", "lastSequence": 3}]});
    let unnamed = logs_of(answered(unnamed)).await.0.expect_err("no name");
    assert!(
        unnamed.starts_with(
            "the Archivist's answer for the streams of the record is no list of streams: "
        ),
        "{unnamed}"
    );
    let page = after_of(
        answered(json!({"events": []})),
        &log_of_resource("res-1"),
        0,
    )
    .await
    .0
    .expect_err("no page");
    assert!(
        page.starts_with(
            "the Archivist's answer for the events of resources/res-1 is no page of events: "
        ),
        "{page}"
    );
}

#[tokio::test]
async fn a_record_the_archivist_does_not_answer_for_or_the_account_cannot_ask_for_is_unread() {
    let unlisted = logs_of(Said::hanging_up()).await.0.expect_err("no listing");
    assert!(
        unlisted.starts_with("the Archivist did not answer for the streams of the record: "),
        "{unlisted}"
    );
    let unread_page = after_of(Said::hanging_up(), &log_of_resource("res-1"), 0)
        .await
        .0
        .expect_err("no page");
    assert!(
        unread_page.starts_with("the Archivist did not answer for the events of resources/res-1: "),
        "{unread_page}"
    );
    let archivist = PlayedArchivist::new(Said::ok(vec![], b"")).await;
    let record = reader(
        "weaver",
        archivist.port,
        Account::refused("Client-credentials grant for xynolog-weaver failed (HTTP 401)"),
    );
    let said = record
        .after(&log_of_resource("res-1"), 0)
        .await
        .expect_err("no page")
        .to_string();
    assert!(
        said.starts_with(
            "the events of resources/res-1 were not asked for: the weaver could not sign in "
        ),
        "{said}"
    );
    assert!(archivist.asked().is_empty());
}
