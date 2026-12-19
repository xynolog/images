//! Which writes the Neo4j store sends again, held over each connection
//! against a stand-in that plays its Neo4j: one the server cancelled to
//! break a deadlock, and none that failed for another cause.

#![cfg(feature = "neo4j")]

mod played;

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use xynolog::types::{AnnotationId, Neo4jGraphConfig, ResourceId};
use xynolog_graph::store::{GraphDatabase, GraphError};
use xynolog_graph_drivers::neo4j::Neo4jGraphDatabase;

use played::{Played, Reply, Request};

/// A failure, as Neo4j states one: its code and its message.
type Said = (&'static str, &'static str);

/// What Neo4j 5.26.28 said of a write of sixteen at once that it cancelled
/// to break a deadlock, word for word.
const CANCELLED: Said = (
    "Neo.TransientError.Transaction.DeadlockDetected",
    "ForsetiClient[transactionId=291504, clientId=15424] can't acquire UpdateLock{owners=ForsetiClient[transactionId=291503, clientId=15419], refCount=1} on NODE_RELATIONSHIP_GROUP_DELETE(280) because holders of that lock are waiting for ForsetiClient[transactionId=291504, clientId=15424].\n Wait list:SharedLock[\nClient[291503] waits for [ForsetiClient[transactionId=291504, clientId=15424]]]",
);

/// What it said of a write that waited for a lock for longer than it was
/// set to allow: as passing a failure as a deadlock, and not one.
const WAITED_TOO_LONG: Said = (
    "Neo.TransientError.Transaction.LockAcquisitionTimeout",
    "The transaction has been terminated. Retry your operation in a new transaction, and you should see a successful result. Unable to acquire lock within configured timeout (db.lock.acquisition.timeout). Unable to acquire lock for resource: NODE with id: 0 within 1000 millis.",
);

/// What the stand-in does with a statement.
enum Answer {
    /// The records it answers, under their fields' names.
    Ran(Value, Value),
    Failed(Said),
    /// Close the connection without a word.
    HangUp,
}

fn wrote() -> Answer {
    Answer::Ran(json!([]), json!([]))
}

/// A statement the stand-in was sent, in the request that carried it, and
/// which transaction it was in, by how many began before that one did.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    transaction: usize,
    request: String,
}

#[derive(Clone, Copy)]
enum Over {
    Bolt,
    QueryApi,
}

/// The Neo4j a test plays: what it answers each statement, by how many came
/// before it.
enum Neo4j {
    Bolt(Bolt),
    QueryApi(Played),
}

impl Neo4j {
    async fn new(over: Over, answer: impl Fn(usize) -> Answer + Send + Sync + 'static) -> Neo4j {
        match over {
            Over::Bolt => Neo4j::Bolt(Bolt::new(answer).await),
            Over::QueryApi => Neo4j::QueryApi(
                Played::new(move |before, request| query_api(answer(before), request)).await,
            ),
        }
    }

    /// The store of it. Nothing is sent by connecting: no test here does.
    fn store(&self) -> Neo4jGraphDatabase {
        // reqwest's TLS takes the process's provider, which a binary installs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let uri = match self {
            Neo4j::Bolt(bolt) => format!("bolt://127.0.0.1:{}", bolt.port),
            Neo4j::QueryApi(http) => format!("http://127.0.0.1:{}", http.port),
        };
        let config: Neo4jGraphConfig = serde_json::from_value(json!({
            "type": "neo4j",
            "uri": uri,
            "username": "neo4j",
            "passwordEnv": "NEO4J_PASSWORD",
            "database": "neo4j",
        }))
        .expect("a Neo4j configuration");
        Neo4jGraphDatabase::new(&config, "played").expect("a store")
    }

    fn asked(&self) -> Vec<Asked> {
        match self {
            Neo4j::Bolt(bolt) => bolt.asked.lock().expect("the statements").clone(),
            Neo4j::QueryApi(http) => {
                let mut begun = 0;
                http.requests()
                    .into_iter()
                    .map(|Request { line, body }| {
                        if !line.contains(OPEN) {
                            begun += 1;
                        }
                        Asked {
                            transaction: begun,
                            request: body,
                        }
                    })
                    .collect()
            }
        }
    }
}

/// The path of the transaction the Query API has open.
const OPEN: &str = "/query/v2/tx/9934";

/// `answer` to `request`, as the Query API writes it.
fn query_api(answer: Answer, request: &Request) -> Reply {
    let mut body = match answer {
        Answer::Ran(fields, values) => json!({"data": {"fields": fields, "values": values}}),
        Answer::Failed((code, message)) => {
            json!({"data": {"fields": [], "values": []}, "errors": [{"code": code, "message": message}]})
        }
        Answer::HangUp => return Reply::HangUp,
    };
    if body.get("errors").is_none() {
        if request.line.contains("/query/v2/tx ") {
            body["transaction"] = json!({"id": "9934", "expires": "2026-12-19T14:39:13Z"});
        } else {
            body["bookmarks"] = json!(["FB:kcwQ"]);
        }
    }
    Reply::Answer(202, body.to_string())
}

/// A Neo4j played over Bolt 5.8, on this host.
struct Bolt {
    port: u16,
    asked: Arc<Mutex<Vec<Asked>>>,
    serving: JoinHandle<()>,
}

impl Bolt {
    async fn new(answer: impl Fn(usize) -> Answer + Send + Sync + 'static) -> Bolt {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("a port");
        let port = listener.local_addr().expect("the port taken").port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let serving = tokio::spawn({
            let asked = Arc::clone(&asked);
            async move {
                loop {
                    let (connection, _) = listener.accept().await.expect("a connection");
                    converse(connection, &answer, &asked).await;
                }
            }
        });
        Bolt {
            port,
            asked,
            serving,
        }
    }
}

impl Drop for Bolt {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

/// One connection, from its handshake until either side closes it. A
/// statement that fails is answered as Neo4j answers one that fails while it
/// runs: RUN with SUCCESS, and then PULL with FAILURE, after which every
/// request is ignored until a RESET.
async fn converse(
    mut connection: TcpStream,
    answer: &(impl Fn(usize) -> Answer + Send + Sync),
    asked: &Mutex<Vec<Asked>>,
) {
    const SUCCESS: u8 = 0x70;
    const RECORD: u8 = 0x71;
    const FAILURE: u8 = 0x7F;
    const RESET: u8 = 0x0F;
    const IGNORED: [u8; 6] = [0, 2, 0xB0, 0x7E, 0, 0];
    let mut proposal = [0; 20];
    connection
        .read_exact(&mut proposal)
        .await
        .expect("a handshake");
    connection
        .write_all(&[0, 0, 8, 5])
        .await
        .expect("Bolt 5.8 chosen");
    let mut open = false;
    let mut failed = false;
    let mut running = wrote();
    while let Some(request) = message(&mut connection).await {
        if failed && request[1] != RESET {
            connection.write_all(&IGNORED).await.expect("answered");
            continue;
        }
        let answers = match request[1] {
            RESET => {
                (open, failed) = (false, false);
                vec![(SUCCESS, json!({}))]
            }
            // HELLO
            0x01 => {
                vec![(
                    SUCCESS,
                    json!({"server": "Neo4j/5.26.28", "connection_id": "bolt-1"}),
                )]
            }
            // BEGIN
            0x11 => {
                open = true;
                let mut asked = asked.lock().expect("the statements");
                let transaction = asked.last().map_or(1, |last: &Asked| last.transaction + 1);
                asked.push(Asked {
                    transaction,
                    request: "BEGIN".to_owned(),
                });
                vec![(SUCCESS, json!({}))]
            }
            // RUN
            0x10 => {
                let mut asked = asked.lock().expect("the statements");
                let last = asked.last().map_or(0, |last: &Asked| last.transaction);
                let before = asked.iter().filter(|one| one.request != "BEGIN").count();
                asked.push(Asked {
                    transaction: if open { last } else { last + 1 },
                    request: String::from_utf8_lossy(&request).into_owned(),
                });
                running = answer(before);
                match &running {
                    Answer::Ran(fields, _) => vec![(SUCCESS, json!({"fields": fields}))],
                    Answer::Failed(_) => vec![(SUCCESS, json!({"fields": []}))],
                    Answer::HangUp => return,
                }
            }
            // PULL
            0x3F => match &running {
                Answer::Ran(_, values) => values
                    .as_array()
                    .expect("a list of records")
                    .iter()
                    .map(|record| (RECORD, record.clone()))
                    .chain([(SUCCESS, json!({"bookmark": "FB:kcwQ"}))])
                    .collect(),
                Answer::Failed((code, message)) => {
                    failed = true;
                    vec![(FAILURE, json!({"neo4j_code": code, "message": message}))]
                }
                Answer::HangUp => return,
            },
            // COMMIT, ROLLBACK
            0x12 | 0x13 => {
                open = false;
                vec![(SUCCESS, json!({"bookmark": "FB:kcwQ"}))]
            }
            // LOGON
            0x6A => vec![(SUCCESS, json!({}))],
            // GOODBYE
            _ => return,
        };
        for (signature, field) in answers {
            let mut said = vec![0xB1, signature];
            pack(&field, &mut said);
            let length = u16::try_from(said.len()).expect("one chunk");
            let mut chunked = length.to_be_bytes().to_vec();
            chunked.append(&mut said);
            chunked.extend([0, 0]);
            connection.write_all(&chunked).await.expect("answered");
        }
    }
}

/// The message the store sent next, out of its chunks, or nothing once it
/// has closed the connection.
async fn message(connection: &mut TcpStream) -> Option<Vec<u8>> {
    let mut message = Vec::new();
    loop {
        let length = usize::from(connection.read_u16().await.ok()?);
        if length == 0 {
            return Some(message);
        }
        let read = message.len();
        message.resize(read + length, 0);
        connection.read_exact(&mut message[read..]).await.ok()?;
    }
}

/// `value` in PackStream, for what Neo4j's answers here hold.
fn pack(value: &Value, out: &mut Vec<u8>) {
    let few = |length: usize| u8::try_from(length).expect("few enough for one byte");
    match value {
        Value::String(text) => {
            out.push(0xD1);
            out.extend(
                u16::try_from(text.len())
                    .expect("a short text")
                    .to_be_bytes(),
            );
            out.extend(text.as_bytes());
        }
        Value::Array(items) => {
            out.extend([0xD4, few(items.len())]);
            items.iter().for_each(|item| pack(item, out));
        }
        Value::Object(entries) => {
            out.extend([0xD8, few(entries.len())]);
            for (name, value) in entries {
                pack(&Value::from(name.as_str()), out);
                pack(value, out);
            }
        }
        other => panic!("the stand-in answers no {other}"),
    }
}

fn resource() -> ResourceId {
    ResourceId::new("res-1").expect("an id")
}

async fn a_write_neo4j_cancelled_to_break_a_deadlock_is_sent_again(over: Over) {
    let neo4j = Neo4j::new(over, |before| match before {
        0 | 1 => Answer::Failed(CANCELLED),
        _ => wrote(),
    })
    .await;
    neo4j
        .store()
        .delete_resource(&resource())
        .await
        .expect("the write took");
    let asked = neo4j.asked();
    assert!(asked[0].request.contains("res-1"), "{:?}", asked[0]);
    let again = |transaction| Asked {
        transaction,
        ..asked[0].clone()
    };
    assert_eq!(asked, [again(1), again(2), again(3)]);
}

async fn a_write_cancelled_every_time_is_given_up_after_eight_and_fails_by_what_neo4j_said(
    over: Over,
) {
    let neo4j = Neo4j::new(over, |_| Answer::Failed(CANCELLED)).await;
    let failed = neo4j
        .store()
        .delete_resource(&resource())
        .await
        .expect_err("cancelled every time");
    let (code, message) = CANCELLED;
    assert!(
        matches!(&failed, GraphError::Answered(said) if *said == format!("{code}: {message}")),
        "{failed:?}"
    );
    assert_eq!(neo4j.asked().len(), 8);
}

async fn an_update_neo4j_cancelled_is_made_again_from_its_read(over: Over) {
    let held = |words: &str| {
        Answer::Ran(
            json!(["a", "tags"]),
            json!([[{
                "id": "ann-1",
                "resourceId": "res-1",
                "motivation": "highlighting",
                "selector": json!({"type": "TextQuoteSelector", "exact": words}).to_string(),
                "exact": words,
                "creator": r#"{"@id":"did:web:example.org:users:ada","@type":"Person"}"#,
                "created": "2020-03-04T05:06:07.000Z",
            }, ["Person"]]]),
        )
    };
    // Another writer changes the annotation between the two attempts.
    let neo4j = Neo4j::new(over, move |before| match before {
        0 => held("first words"),
        1 => Answer::Failed(CANCELLED),
        2 => held("other words"),
        _ => wrote(),
    })
    .await;
    let updates =
        json!({"body": [{"type": "TextualBody", "value": "Place", "purpose": "tagging"}]});
    let updated = neo4j
        .store()
        .update_annotation(
            &AnnotationId::new("ann-1").expect("an id"),
            updates.as_object().expect("an object"),
        )
        .await
        .expect("the update took");
    let updated = serde_json::to_value(updated).expect("JSON");
    assert_eq!(updated["target"]["selector"]["exact"], "other words");
    let statements: Vec<Asked> = neo4j
        .asked()
        .into_iter()
        .filter(|asked| asked.request != "BEGIN")
        .collect();
    let [read, cancelled, again, written] = statements.as_slice() else {
        panic!("{statements:?}");
    };
    assert_eq!((read.transaction, cancelled.transaction), (1, 1));
    assert_eq!((again.transaction, written.transaction), (2, 2));
    assert_eq!(read.request, again.request);
    assert!(
        cancelled.request.contains("first words"),
        "{}",
        cancelled.request
    );
    assert!(
        written.request.contains("other words"),
        "{}",
        written.request
    );
}

async fn a_write_that_failed_for_another_cause_is_sent_once(over: Over) {
    let neo4j = Neo4j::new(over, |_| Answer::Failed(WAITED_TOO_LONG)).await;
    let failed = neo4j
        .store()
        .delete_resource(&resource())
        .await
        .expect_err("failed");
    let (code, message) = WAITED_TOO_LONG;
    assert!(
        matches!(&failed, GraphError::Answered(said) if *said == format!("{code}: {message}")),
        "{failed:?}"
    );
    assert_eq!(neo4j.asked().len(), 1);
}

async fn a_write_neo4j_took_and_never_answered_is_sent_once(over: Over) {
    let neo4j = Neo4j::new(over, |_| Answer::HangUp).await;
    let failed = neo4j
        .store()
        .delete_resource(&resource())
        .await
        .expect_err("never answered");
    assert!(matches!(failed, GraphError::Unreached(_)), "{failed:?}");
    assert_eq!(neo4j.asked().len(), 1);
}

/// Each check, over each connection.
macro_rules! over_each_connection {
    ($($check:ident),* $(,)?) => {
        mod over_bolt {
            $(#[tokio::test(start_paused = true)]
            async fn $check() {
                super::$check(super::Over::Bolt).await;
            })*
        }
        mod over_the_query_api {
            $(#[tokio::test(start_paused = true)]
            async fn $check() {
                super::$check(super::Over::QueryApi).await;
            })*
        }
    };
}

over_each_connection!(
    a_write_neo4j_cancelled_to_break_a_deadlock_is_sent_again,
    a_write_cancelled_every_time_is_given_up_after_eight_and_fails_by_what_neo4j_said,
    an_update_neo4j_cancelled_is_made_again_from_its_read,
    a_write_that_failed_for_another_cause_is_sent_once,
    a_write_neo4j_took_and_never_answered_is_sent_once,
);
