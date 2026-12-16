//! The anchored-text store, held to what it promises its caller and to what
//! the Archivist that keeps it requires.
//!
//! Its caller is promised that an outcome written is the outcome read, that a
//! miss of any kind is `None` and never a failure, that a write that returns
//! has been kept, and that a listing names the keys a read would answer for.
//! The Archivist is played here over real HTTP, as
//! `protocol/specs/src/archivist/openapi.json` states its four operations of
//! the store: it keeps what it is sent, and answers it back as it was sent.
//! What the Archivist's own reader requires of an entry is required here of
//! every entry sent (`entry_sent`); that it keeps and answers it so is the
//! Archivist's suite's to hold.
//!
//! What the store logs is not read here: the logging writes to stdout, and
//! no test of the workspace captures it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use percent_encoding::percent_decode_str;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use xynolog::read_as;
use xynolog::types::{AnchoredTextEntry, ExtractionOutcome, ResourceId};
use xynolog_http_transport::service_account::SignInError;
use xynolog_service::archivist::Authorizes;
use xynolog_smelter_follow::anchored::{AnchoredTextStore, AnchoredTexts, Unmade};

const STAMP: &str = "reader-1+engine-1";
const OTHER_STAMP: &str = "reader-2+engine-1";
const TOKEN: &str = "Bearer the-smelters-own-token";

const KEY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const OTHER_KEY: &str = "3f2a9c1e7b4d4e0a9f6c5d8e1b2a7c403f2a9c1e7b4d4e0a9f6c5d8e1b2a7c40";

const WRITE_PATH: &str = "/resources/res-1/anchored-text";
const READ_PATH: &str = "/resources/res-1/anchored-text/stored";
const STAMP_PATH: &str = "/anchored-text/stamp";
const LIST_PATH: &str = "/anchored-text/entries";

fn resource() -> ResourceId {
    ResourceId::new("res-1").expect("a resource's id")
}

fn outcome(of: Value) -> ExtractionOutcome {
    serde_json::from_value(of).expect("an outcome as the schema states one")
}

/// A word of a text, at these offsets, on the first page at one place.
fn item(start: u64, end: u64) -> Value {
    json!({"start": start, "end": end, "page": 1, "x": 72, "y": 720, "width": 30, "height": 12})
}

/// The same, with some of its members said otherwise.
fn item_with(start: u64, end: u64, otherwise: Value) -> Value {
    let mut item = item(start, end);
    for (name, value) in otherwise.as_object().expect("members") {
        item[name] = value.clone();
    }
    item
}

fn words() -> Value {
    json!([item(0, 5), item_with(6, 10, json!({"x": 110, "width": 24}))])
}

fn extracted() -> ExtractionOutcome {
    outcome(json!({"kind": "extracted", "text": "alpha beta", "items": words(), "method": "ocr"}))
}

fn whole() -> ExtractionOutcome {
    outcome(json!({
        "kind": "extracted",
        "text": "alpha beta",
        "items": words(),
        "method": "ocr",
        "pdfClass": "C",
        "ocrConfidence": {"mean": 91.5, "lowConfidenceWords": 1, "totalWords": 2},
        "unreadPages": [2],
    }))
}

fn empty() -> ExtractionOutcome {
    outcome(
        json!({"kind": "extracted", "text": "", "items": [], "method": "pdf-text-layer", "pdfClass": "A"}),
    )
}

fn declined() -> ExtractionOutcome {
    outcome(json!({"kind": "declined", "declined": "encrypted"}))
}

/// Every outcome the store writes, by what it is.
fn outcomes() -> Vec<(&'static str, ExtractionOutcome)> {
    vec![
        ("a text", extracted()),
        ("a text with all an outcome may say of itself", whole()),
        ("a text of nothing", empty()),
        ("a decline", declined()),
    ]
}

/// An entry as the store sends one, made here by hand.
fn by_hand() -> Value {
    json!({
        "v": 3,
        "stamp": STAMP,
        "text": "alpha",
        "lines": [{"p": 1, "y": 720, "h": 12, "words": [[72, 30, 0, 5]]}],
        "method": "ocr",
    })
}

fn without(member: &str) -> Value {
    let mut entry = by_hand();
    entry.as_object_mut().expect("members").remove(member);
    entry
}

fn with(member: &str, value: Value) -> Value {
    let mut entry = by_hand();
    entry[member] = value;
    entry
}

fn with_words(words: Value) -> Value {
    with(
        "lines",
        json!([{"p": 1, "y": 720, "h": 12, "words": words}]),
    )
}

// ── The Archivist, played ──────────────────────────────────────────────

/// One request, as it arrived.
#[derive(Clone, Debug)]
struct Asked {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

/// An answer a test puts in place of the played Archivist's own.
#[derive(Clone)]
struct Said {
    status: u16,
    body: Vec<u8>,
    /// Close the connection without a word.
    hang_up: bool,
}

impl Said {
    fn answering(status: u16, body: &[u8]) -> Said {
        Said {
            status,
            body: body.to_vec(),
            hang_up: false,
        }
    }

    /// A failure of the Archivist's own.
    fn failure() -> Said {
        Said::answering(500, br#"{"error":"internal error"}"#)
    }

    fn nothing() -> Said {
        Said {
            hang_up: true,
            ..Said::failure()
        }
    }
}

#[derive(Default)]
struct Played {
    asked: Vec<Asked>,
    entries: BTreeMap<String, Vec<u8>>,
    stamp: Option<String>,
    /// Answers in place of its own, by the method and the start of the path
    /// they are of.
    says: Vec<(String, Said)>,
}

/// The Archivist's four operations of the anchored-text store, over
/// HTTP/1.1, one request for each connection. It keeps each entry it is sent
/// as it was sent, and states the stamp it was last told.
struct PlayedArchivist {
    port: u16,
    played: Arc<Mutex<Played>>,
    serving: JoinHandle<()>,
}

impl PlayedArchivist {
    async fn new() -> PlayedArchivist {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("a port is taken");
        let port = listener.local_addr().expect("the port taken").port();
        let played: Arc<Mutex<Played>> = Arc::default();
        let serving = tokio::spawn({
            let played = played.clone();
            async move {
                loop {
                    let (connection, _) = listener.accept().await.expect("a connection");
                    tokio::spawn(answer(connection, played.clone()));
                }
            }
        });
        PlayedArchivist {
            port,
            played,
            serving,
        }
    }

    fn played(&self) -> MutexGuard<'_, Played> {
        self.played.lock().expect("no test panics holding it")
    }

    /// Keep a document under a key, written compact, its members in the
    /// order given.
    fn put(&self, key: &str, document: &Value) {
        self.played().entries.insert(
            key.to_owned(),
            serde_json::to_vec(document).expect("written"),
        );
    }

    /// Answer each request of an operation as `said`: `start` is its method
    /// and the start of its path.
    fn says(&self, start: &str, said: Said) {
        self.played().says.push((start.to_owned(), said));
    }

    fn asked(&self) -> Vec<Asked> {
        self.played().asked.clone()
    }

    /// Each request of an operation, in order.
    fn sent(&self, method: &str, path: &str) -> Vec<Asked> {
        self.asked()
            .into_iter()
            .filter(|asked| asked.method == method && asked.path == path)
            .collect()
    }

    fn stamp(&self) -> Option<String> {
        self.played().stamp.clone()
    }

    /// A store of this Archivist, under a stamp.
    fn store(&self, stamp: &str, account: Account) -> AnchoredTextStore<Account> {
        // As a service's binary does before it makes any client. Already
        // installed by another test of this process: one is enough.
        let _ = rustls::crypto::ring::default_provider().install_default();
        AnchoredTextStore::new("smelter", "127.0.0.1", self.port, account, stamp.to_owned())
            .expect("a store is made")
    }

    fn store_of(&self) -> AnchoredTextStore<Account> {
        self.store(STAMP, Account::signing_in())
    }
}

impl Drop for PlayedArchivist {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

fn said_in_place(played: &Played, method: &str, path: &str) -> Option<Said> {
    let asked = format!("{method} {path}");
    played
        .says
        .iter()
        .find(|(start, _)| asked.starts_with(start.as_str()))
        .map(|(_, said)| said.clone())
}

/// What the played Archivist answers a request with, as it is not told
/// otherwise.
fn its_own(played: &mut Played, asked: &Asked) -> (u16, Vec<u8>) {
    match (asked.method.as_str(), asked.path.as_str()) {
        ("PUT", STAMP_PATH) => {
            let stated: Value = serde_json::from_slice(&asked.body).expect("a stamp is JSON");
            played.stamp = Some(
                stated["stamp"]
                    .as_str()
                    .expect("a stamp is text")
                    .to_owned(),
            );
            (204, Vec::new())
        }
        ("GET", LIST_PATH) => {
            let checksums: Vec<&String> = played.entries.keys().collect();
            (
                200,
                serde_json::to_vec(&json!({"checksums": checksums})).expect("written"),
            )
        }
        ("PUT", _) => {
            let write: Value = serde_json::from_slice(&asked.body).expect("a write is JSON");
            let key = write["contentChecksum"].as_str().expect("a key").to_owned();
            played
                .entries
                .insert(key, serde_json::to_vec(&write["entry"]).expect("written"));
            (204, Vec::new())
        }
        _ => {
            let key = &asked.query["contentChecksum"];
            match played.entries.get(key) {
                Some(held) => (200, held.clone()),
                None => (
                    404,
                    br#"{"error":"No entry is stored for this content"}"#.to_vec(),
                ),
            }
        }
    }
}

async fn answer(mut connection: TcpStream, played: Arc<Mutex<Played>>) {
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
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let query = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').expect("a name and a value");
            let value = percent_decode_str(value)
                .decode_utf8()
                .expect("UTF-8")
                .into_owned();
            (name.to_owned(), value)
        })
        .collect();
    let asked = Asked {
        method: method.to_owned(),
        path: path.to_owned(),
        query,
        headers,
        body,
    };
    let answered = {
        let mut played = played.lock().expect("no test panics holding it");
        played.asked.push(asked.clone());
        match said_in_place(&played, method, path) {
            Some(Said { hang_up: true, .. }) => None,
            Some(said) => Some((said.status, said.body)),
            None => Some(its_own(&mut played, &asked)),
        }
    };
    if let Some((status, answer)) = answered {
        let reason = reqwest::StatusCode::from_u16(status)
            .expect("a status")
            .canonical_reason()
            .expect("a status with a phrase");
        let mut whole = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            answer.len()
        )
        .into_bytes();
        whole.extend_from_slice(&answer);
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
    refused: bool,
}

impl Account {
    fn signing_in() -> Account {
        Account { refused: false }
    }

    fn refused() -> Account {
        Account { refused: true }
    }
}

impl Authorizes for Account {
    async fn authorization(&self) -> Result<String, SignInError> {
        if self.refused {
            return Err(SignInError::Refused {
                status: 401,
                message: "Client-credentials grant for xynolog-smelter failed (HTTP 401)"
                    .to_owned(),
            });
        }
        Ok(TOKEN.to_owned())
    }
}

/// The entry the last write of a key sent, as the Archivist's reader takes
/// it: each thing it requires is required here.
///
/// It takes an entry of version 3 under the stamp stated: a decline that is
/// text, or a text, a method and lines whose words are four numbers each.
/// It hands a word's offsets on as they are stored, to readers that take
/// only a whole number for one: so here an offset is sent as one.
fn entry_sent(archivist: &PlayedArchivist, key: &str) -> Map<String, Value> {
    let writes = archivist.sent("PUT", WRITE_PATH);
    let write: Value = serde_json::from_slice(&writes.last().expect("a write was sent").body)
        .expect("a write is JSON");
    assert_eq!(write["contentChecksum"], json!(key));
    let entry = write["entry"]
        .as_object()
        .expect("an entry is an object")
        .clone();
    assert_eq!(entry["v"], json!(3));
    assert_eq!(entry["stamp"].as_str(), archivist.stamp().as_deref());
    if entry.contains_key("declined") {
        assert!(entry["declined"].is_string());
        return entry;
    }
    assert!(entry["text"].is_string());
    assert!(entry["method"].is_string());
    for line in entry["lines"].as_array().expect("lines") {
        assert!(line["p"].is_u64());
        assert!(line["y"].is_number());
        assert!(line["h"].is_number());
        for word in line["words"].as_array().expect("words") {
            let word = word.as_array().expect("a word is a list");
            assert_eq!(word.len(), 4);
            assert!(word.iter().all(Value::is_number));
            let (start, end) = (
                word[2].as_u64().expect("a whole start"),
                word[3].as_u64().expect("a whole end"),
            );
            assert!(start <= end);
        }
    }
    entry
}

/// What a store sent of an outcome it wrote, and what a store of the same
/// stamp reads back.
async fn kept(outcome: &ExtractionOutcome) -> (PlayedArchivist, Option<ExtractionOutcome>) {
    let archivist = PlayedArchivist::new().await;
    archivist
        .store_of()
        .write(&resource(), KEY, outcome)
        .await
        .expect("kept");
    let read = archivist.store_of().read(&resource(), KEY).await;
    (archivist, read)
}

// ── What is sent, and what is read back ────────────────────────────────

#[tokio::test]
async fn an_outcome_is_read_back_as_it_was_written() {
    for (what, outcome) in outcomes() {
        let (_, read) = kept(&outcome).await;
        assert_eq!(read, Some(outcome), "{what}");
    }
}

#[tokio::test]
async fn every_entry_sent_is_one_the_archivist_takes_and_the_schema_allows() {
    for (what, outcome) in outcomes() {
        let (archivist, _) = kept(&outcome).await;
        let entry = entry_sent(&archivist, KEY);
        // Which outcome it is, the entry's own shape says: no `kind` is sent.
        assert!(!entry.contains_key("kind"), "{what}");
        read_as::<AnchoredTextEntry>(Value::Object(entry.clone())).expect("the schema allows it");
        let [write] = &archivist.sent("PUT", WRITE_PATH)[..] else {
            panic!("one write of {what}");
        };
        // `v` and `stamp` first, compact, and each number sent as it is read back: one that was whole is whole.
        let head = format!(r#"{{"contentChecksum":"{KEY}","entry":{{"v":3,"stamp":"{STAMP}","#);
        assert!(
            write.body.starts_with(head.as_bytes()),
            "{what}: {}",
            String::from_utf8_lossy(&write.body)
        );
        let again =
            serde_json::to_vec(&json!({"contentChecksum": KEY, "entry": entry})).expect("written");
        assert_eq!(
            String::from_utf8_lossy(&write.body),
            String::from_utf8_lossy(&again),
            "{what}"
        );
    }
}

#[tokio::test]
async fn an_entry_is_its_text_its_lines_and_what_the_outcome_says_of_itself_by_the_wires_names() {
    let (archivist, _) = kept(&whole()).await;
    assert_eq!(
        Value::Object(entry_sent(&archivist, KEY)),
        json!({
            "v": 3,
            "stamp": STAMP,
            "text": "alpha beta",
            "lines": [{"p": 1, "y": 720, "h": 12, "words": [[72, 30, 0, 5], [110, 24, 6, 10]]}],
            "method": "ocr",
            "pdfClass": "C",
            "ocrConfidence": {"mean": 91.5, "lowConfidenceWords": 1, "totalWords": 2},
            "unreadPages": [2],
        })
    );
}

#[tokio::test]
async fn a_decline_is_its_class_and_nothing_else() {
    let (archivist, _) = kept(&declined()).await;
    assert_eq!(
        Value::Object(entry_sent(&archivist, KEY)),
        json!({"v": 3, "stamp": STAMP, "declined": "encrypted"})
    );
}

#[tokio::test]
async fn a_run_of_items_that_share_a_page_a_y_and_a_height_is_one_line() {
    let items = json!([
        item(0, 3),
        item_with(4, 7, json!({"x": 110})),
        // another y
        item_with(8, 11, json!({"y": 700})),
        // the same y, and another height
        item_with(12, 15, json!({"y": 700, "height": 9})),
        // the same y and height, on the next page
        item_with(16, 19, json!({"y": 700, "height": 9, "page": 2})),
        // where the first line was: a run of its own all the same
        item(20, 23),
    ]);
    let outcome = outcome(json!({
        "kind": "extracted",
        "text": "one two six ten elf six",
        "items": items,
        "method": "pdf-text-layer",
    }));
    let (archivist, read) = kept(&outcome).await;
    assert_eq!(
        entry_sent(&archivist, KEY)["lines"],
        json!([
            {"p": 1, "y": 720, "h": 12, "words": [[72, 30, 0, 3], [110, 30, 4, 7]]},
            {"p": 1, "y": 700, "h": 12, "words": [[72, 30, 8, 11]]},
            {"p": 1, "y": 700, "h": 9, "words": [[72, 30, 12, 15]]},
            {"p": 2, "y": 700, "h": 9, "words": [[72, 30, 16, 19]]},
            {"p": 1, "y": 720, "h": 12, "words": [[72, 30, 20, 23]]},
        ])
    );
    // No item is moved to make a line, so the items come back in the order they were given.
    assert_eq!(read, Some(outcome));
}

#[tokio::test]
async fn a_place_that_is_no_whole_number_or_is_below_0_is_kept_as_it_is() {
    let placed = item_with(
        0,
        1,
        json!({"x": -3.5, "y": 71.25, "width": 0.5, "height": 11.75}),
    );
    let outcome =
        outcome(json!({"kind": "extracted", "text": "x", "items": [placed], "method": "ocr"}));
    let (archivist, read) = kept(&outcome).await;
    assert_eq!(
        entry_sent(&archivist, KEY)["lines"],
        json!([{"p": 1, "y": 71.25, "h": 11.75, "words": [[-3.5, 0.5, 0, 1]]}])
    );
    assert_eq!(read, Some(outcome));
}

#[tokio::test]
async fn a_words_offsets_are_sent_as_its_item_states_them_and_the_text_as_it_is() {
    // A face and a script capital A ahead of two words. Each is one code point and two of UTF-16's units, so the
    // first word is the code points 2 to 7 and nothing else would count it so. The store counts nothing.
    let text = "\u{1f600} \u{1d49c}lpha beta";
    let items = json!([item(2, 7), item_with(8, 12, json!({"x": 110, "width": 24}))]);
    let outcome = outcome(json!({
        "kind": "extracted",
        "text": text,
        "items": items,
        "method": "pdf-text-layer",
        "pdfClass": "A",
    }));
    let (archivist, read) = kept(&outcome).await;
    let entry = entry_sent(&archivist, KEY);
    assert_eq!(entry["text"], json!(text));
    assert_eq!(
        entry["lines"],
        json!([{"p": 1, "y": 720, "h": 12, "words": [[72, 30, 2, 7], [110, 24, 8, 12]]}])
    );
    // The text is sent as UTF-8, and not as escapes of UTF-16's units.
    let [write] = &archivist.sent("PUT", WRITE_PATH)[..] else {
        panic!("one write");
    };
    assert!(
        write
            .body
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    );
    assert_eq!(read, Some(outcome));
}

// ── What is asked of the Archivist ─────────────────────────────────────

#[tokio::test]
async fn the_stamp_is_stated_once_before_the_first_write_or_listing_and_each_request_is_the_accounts()
 {
    let archivist = PlayedArchivist::new().await;
    let store = archivist.store_of();
    store.read(&resource(), KEY).await;
    store
        .write(&resource(), KEY, &extracted())
        .await
        .expect("kept");
    store
        .write(&resource(), OTHER_KEY, &declined())
        .await
        .expect("kept");
    store.list().await.expect("listed");

    let asked = archivist.asked();
    let operations: Vec<(&str, &str)> = asked
        .iter()
        .map(|asked| (asked.method.as_str(), asked.path.as_str()))
        .collect();
    assert_eq!(
        operations,
        [
            ("GET", READ_PATH),
            ("PUT", STAMP_PATH),
            ("PUT", WRITE_PATH),
            ("PUT", WRITE_PATH),
            ("GET", LIST_PATH)
        ]
    );
    assert_eq!(
        asked[0].query,
        BTreeMap::from([("contentChecksum".to_owned(), KEY.to_owned())])
    );
    let stated: Value = serde_json::from_slice(&asked[1].body).expect("JSON");
    assert_eq!(stated, json!({"stamp": STAMP}));
    assert!(
        asked
            .iter()
            .all(|asked| asked.headers["authorization"] == TOKEN)
    );
    assert_eq!(archivist.stamp().as_deref(), Some(STAMP));
}

#[tokio::test]
async fn writes_made_at_once_all_write_and_state_the_stamp_once() {
    let archivist = PlayedArchivist::new().await;
    let store = archivist.store_of();
    let (resource, outcome) = (resource(), extracted());
    let writes =
        [KEY, KEY, OTHER_KEY, KEY, OTHER_KEY].map(|key| store.write(&resource, key, &outcome));
    for written in futures::future::join_all(writes).await {
        written.expect("kept");
    }
    assert_eq!(store.read(&resource, KEY).await, Some(extracted()));
    assert_eq!(store.read(&resource, OTHER_KEY).await, Some(extracted()));

    assert_eq!(archivist.sent("PUT", STAMP_PATH).len(), 1);
    assert_eq!(archivist.sent("PUT", WRITE_PATH).len(), 5);
}

#[tokio::test]
async fn an_entry_the_archivist_keeps_is_read_as_the_outcome_its_shape_says_and_is_listed() {
    let archivist = PlayedArchivist::new().await;
    let store = archivist.store_of();
    archivist.put(KEY, &by_hand());
    archivist.put(
        OTHER_KEY,
        &json!({"v": 3, "stamp": STAMP, "declined": "corrupt"}),
    );

    assert_eq!(
        store.read(&resource(), KEY).await,
        Some(outcome(
            json!({"kind": "extracted", "text": "alpha", "items": [item(0, 5)], "method": "ocr"})
        ))
    );
    assert_eq!(
        store.read(&resource(), OTHER_KEY).await,
        Some(outcome(json!({"kind": "declined", "declined": "corrupt"})))
    );
    let mut both = vec![KEY.to_owned(), OTHER_KEY.to_owned()];
    both.sort();
    assert_eq!(store.list().await.expect("listed"), both);
}

// ── A miss ─────────────────────────────────────────────────────────────

/// What a store reads of `document`, kept under `KEY`.
async fn read_of(document: &Value) -> Option<ExtractionOutcome> {
    let archivist = PlayedArchivist::new().await;
    archivist.put(KEY, document);
    archivist.store_of().read(&resource(), KEY).await
}

#[tokio::test]
async fn an_entry_of_another_version_or_under_another_stamp_is_a_miss() {
    let of_another_writer = [
        ("another version", with("v", json!(2))),
        ("another stamp", with("stamp", json!(OTHER_STAMP))),
        (
            "a decline of another version",
            json!({"v": 2, "stamp": STAMP, "declined": "encrypted"}),
        ),
        (
            "a decline under another stamp",
            json!({"v": 3, "stamp": OTHER_STAMP, "declined": "encrypted"}),
        ),
    ];
    for (what, document) in of_another_writer {
        assert_eq!(read_of(&document).await, None, "{what}");
    }
}

#[tokio::test]
async fn what_is_no_entry_is_a_miss() {
    let no_entries = [
        ("no text", without("text")),
        ("no lines", without("lines")),
        ("no method", without("method")),
        ("no stamp", without("stamp")),
        (
            "a method there is none of",
            with("method", json!("guesswork")),
        ),
        ("a member no entry has", with("kind", json!("extracted"))),
        (
            "a text and a decline at once",
            with("declined", json!("encrypted")),
        ),
        (
            "a decline of no class",
            json!({"v": 3, "stamp": STAMP, "declined": "unwilling"}),
        ),
        (
            "a line with no page",
            with("lines", json!([{"y": 720, "h": 12, "words": []}])),
        ),
        ("a word of three numbers", with_words(json!([[72, 30, 0]]))),
        ("a word that is text", with_words(json!(["alpha"]))),
        (
            "an offset that is no whole number",
            with_words(json!([[72, 30, 0.5, 5]])),
        ),
        ("an offset below 0", with_words(json!([[72, 30, -1, 5]]))),
    ];
    for (what, document) in no_entries {
        assert_eq!(read_of(&document).await, None, "{what}");
    }
}

#[tokio::test]
async fn an_answer_that_is_no_entry_is_a_miss() {
    let answers = [
        (
            "none is kept",
            Said::answering(404, br#"{"error":"No entry is stored for this content"}"#),
        ),
        (
            "the resource has other bytes",
            Said::answering(409, br#"{"error":"The resource's content is another"}"#),
        ),
        ("no JSON", Said::answering(200, b"{ this is not json")),
        ("no object", Said::answering(200, b"null")),
    ];
    for (what, said) in answers {
        let archivist = PlayedArchivist::new().await;
        archivist.says("GET /resources/", said);
        assert_eq!(
            archivist.store_of().read(&resource(), KEY).await,
            None,
            "{what}"
        );
    }
}

#[tokio::test]
async fn a_read_the_archivist_could_not_answer_is_a_miss() {
    for (what, said) in [
        ("a failure of its own", Said::failure()),
        ("no answer", Said::nothing()),
    ] {
        let archivist = PlayedArchivist::new().await;
        archivist.says("GET /resources/", said);
        assert_eq!(
            archivist.store_of().read(&resource(), KEY).await,
            None,
            "{what}"
        );
    }
}

// ── A failure ──────────────────────────────────────────────────────────

#[tokio::test]
async fn a_write_the_archivist_did_not_keep_fails_naming_the_resource_and_the_key() {
    let answers = [
        (
            "the resource has other bytes",
            Said::answering(409, br#"{"error":"The resource's content is another"}"#),
        ),
        ("a failure of its own", Said::failure()),
        ("no answer", Said::nothing()),
    ];
    for (what, said) in answers {
        let archivist = PlayedArchivist::new().await;
        archivist.says("PUT /resources/", said);
        let failed = archivist
            .store_of()
            .write(&resource(), KEY, &extracted())
            .await
            .expect_err("the write fails");
        let named = failed
            .0
            .find("res-1")
            .is_some_and(|at| failed.0[at..].contains(KEY));
        assert!(named, "{what}: {}", failed.0);
    }
}

#[tokio::test]
async fn a_stamp_the_archivist_did_not_take_fails_the_write_and_the_listing_and_sends_neither() {
    let archivist = PlayedArchivist::new().await;
    let store = archivist.store_of();
    archivist.says("PUT /anchored-text/stamp", Said::failure());

    let failed = store
        .write(&resource(), KEY, &extracted())
        .await
        .expect_err("the write fails");
    assert!(failed.0.contains(STAMP), "{}", failed.0);
    let failed = store.list().await.expect_err("the listing fails");
    assert!(failed.0.contains(STAMP), "{}", failed.0);
    assert!(archivist.sent("PUT", WRITE_PATH).is_empty());
    assert!(archivist.sent("GET", LIST_PATH).is_empty());
}

#[tokio::test]
async fn a_listing_the_archivist_did_not_answer_fails() {
    let answers = [
        ("a failure of its own", Said::failure()),
        ("no listing", Said::answering(200, br#"{"keys":[]}"#)),
        ("no answer", Said::nothing()),
    ];
    for (what, said) in answers {
        let archivist = PlayedArchivist::new().await;
        archivist.says("GET /anchored-text/entries", said);
        assert!(archivist.store_of().list().await.is_err(), "{what}");
    }
}

#[tokio::test]
async fn an_account_that_could_not_sign_in_fails_a_write_and_misses_a_read() {
    let archivist = PlayedArchivist::new().await;
    let store = archivist.store(STAMP, Account::refused());

    let failed = store
        .write(&resource(), KEY, &extracted())
        .await
        .expect_err("the write fails");
    assert!(failed.0.contains("could not sign in"), "{}", failed.0);
    assert_eq!(store.read(&resource(), KEY).await, None);
    assert!(archivist.asked().is_empty());
}

#[tokio::test]
async fn a_number_that_is_not_finite_makes_no_entry_and_nothing_is_sent() {
    for place in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        let archivist = PlayedArchivist::new().await;
        let ExtractionOutcome::ExtractedText(mut text) = outcome(
            json!({"kind": "extracted", "text": "alpha", "items": [item(0, 5)], "method": "ocr"}),
        ) else {
            panic!("a text");
        };
        text.items[0].x = place;

        let failed = archivist
            .store_of()
            .write(&resource(), KEY, &ExtractionOutcome::ExtractedText(text))
            .await
            .expect_err("no entry is made");
        assert!(failed.0.contains("makes no entry"), "{place}: {}", failed.0);
        assert!(archivist.asked().is_empty(), "{place}");
    }
}

#[test]
fn a_stamp_that_is_empty_or_has_white_space_in_it_is_no_stores_stamp() {
    // The Archivist keeps the stamp as a file of one line, and takes no stamp with white space in it.
    for stamp in ["", " ", " reader-1", "reader-1\n", "reader 1"] {
        let unmade = AnchoredTextStore::new(
            "smelter",
            "127.0.0.1",
            1,
            Account::signing_in(),
            stamp.to_owned(),
        );
        assert!(
            matches!(unmade, Err(Unmade::Stamp(refused)) if refused == stamp),
            "{stamp:?}"
        );
    }
}
