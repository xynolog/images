//! Which statements the JanusGraph store sends again, held against a
//! stand-in that plays its Gremlin server over real HTTP: one the server
//! cancelled to break a deadlock, unless it may have written by then, and
//! none that failed for another cause.

#![cfg(feature = "janusgraph")]

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use xynolog::types::{JanusGraphConfig, ResourceId};
use xynolog_graph::store::{GraphDatabase, GraphError, GraphReader};
use xynolog_graph_drivers::gremlin::store::JanusGraphDatabase;

/// What JanusGraph 1.2.0 answered a write of eight at once that its storage
/// cancelled to break a deadlock, word for word, but for its stack trace,
/// which is left out.
const CANCELLED: &str = r#"{"message": "(JE 18.3.12) Deadlock was detected. Locker: \"863004966 170_gremlin-server-exec-8_Txn\" was chosen randomly as the victim.\nDB: graphindex. Timeout: 500ms.\nLocker: \"292984934 304_gremlin-server-exec-1_Txn\" waits for lock: 1829051455(LSN: 0x0/0x4f5c, requestType: WRITE).\nLocker: \"863004966 170_gremlin-server-exec-8_Txn\" owns lock: 1829051455(LSN: 0x0/0x4f5c, ownedType: null). Locker: \"863004966 170_gremlin-server-exec-8_Txn\" waits for lock: 1081948444(LSN: 0x0/0x55ba, requestType: WRITE).\n", "Exception-Class": "com.sleepycat.je.DeadlockException", "exceptions": ["com.sleepycat.je.DeadlockException"], "requestId": "97153d52-30a9-480f-9c00-bc59470f1992"}"#;

/// What the stand-in does with a request it has read.
enum Reply {
    Answer(u16, String),
    /// Close the connection without a word.
    HangUp,
}

fn cancelled() -> Reply {
    Reply::Answer(500, CANCELLED.to_owned())
}

/// What the server answers a statement whose last traversal answered
/// `results`, each as typed GraphSON.
fn results(results: &[Value]) -> Reply {
    Reply::Answer(
        200,
        json!({"result": {"data": {"@type": "g:List", "@value": results}}}).to_string(),
    )
}

/// A Gremlin server a test plays: what it does with each request, by how
/// many came before it, and the statements it was sent.
struct Played {
    port: u16,
    sent: Arc<Mutex<Vec<String>>>,
    serving: JoinHandle<()>,
}

impl Played {
    async fn new(replies: impl Fn(usize) -> Reply + Send + 'static) -> Played {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("a port");
        let port = listener.local_addr().expect("the port taken").port();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let serving = tokio::spawn({
            let sent = Arc::clone(&sent);
            async move {
                loop {
                    let (connection, _) = listener.accept().await.expect("a connection");
                    let mut connection = BufReader::new(connection);
                    let statement = statement(&mut connection).await;
                    let before = {
                        let mut sent = sent.lock().expect("the statements");
                        sent.push(statement);
                        sent.len() - 1
                    };
                    if let Reply::Answer(status, body) = replies(before) {
                        let answer = format!(
                            "HTTP/1.1 {status} Played\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        connection
                            .write_all(answer.as_bytes())
                            .await
                            .expect("answered");
                    }
                }
            }
        });
        Played {
            port,
            sent,
            serving,
        }
    }

    fn store(&self) -> JanusGraphDatabase {
        // reqwest's TLS, where another store's feature links it, takes the
        // process's provider, which a binary installs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let config: JanusGraphConfig = serde_json::from_value(
            json!({"type": "janusgraph", "host": "127.0.0.1", "port": self.port}),
        )
        .expect("a JanusGraph configuration");
        JanusGraphDatabase::new(&config).expect("a store")
    }

    fn sent(&self) -> Vec<String> {
        self.sent.lock().expect("the statements").clone()
    }
}

impl Drop for Played {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

/// The statement a request carries, the request read whole.
async fn statement(connection: &mut BufReader<TcpStream>) -> String {
    let mut length = 0;
    loop {
        let mut line = String::new();
        connection.read_line(&mut line).await.expect("a header");
        if line == "\r\n" {
            break;
        }
        if let Some((name, stated)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = stated.trim().parse().expect("a length");
        }
    }
    let mut body = vec![0; length];
    connection.read_exact(&mut body).await.expect("a body");
    let request: Value = serde_json::from_slice(&body).expect("a request");
    request["gremlin"].as_str().expect("a statement").to_owned()
}

fn resource() -> ResourceId {
    ResourceId::new("res-1").expect("an id")
}

/// What JanusGraph said of the write it cancelled.
fn said() -> String {
    let cancelled: Value = serde_json::from_str(CANCELLED).expect("JSON");
    cancelled["message"].as_str().expect("a message").to_owned()
}

#[tokio::test(start_paused = true)]
async fn a_write_the_server_cancelled_to_break_a_deadlock_is_sent_again() {
    let server = Played::new(|before| match before {
        0 | 1 => cancelled(),
        _ => results(&[]),
    })
    .await;
    server
        .store()
        .delete_resource(&resource())
        .await
        .expect("the write took");
    let sent = server.sent();
    assert_eq!(sent.len(), 3);
    assert!(sent[0].contains("'res-1'"), "{}", sent[0]);
    assert!(sent.iter().all(|again| *again == sent[0]), "{sent:?}");
}

#[tokio::test(start_paused = true)]
async fn a_write_cancelled_every_time_is_given_up_after_eight_and_fails_by_what_the_server_said() {
    let server = Played::new(|_| cancelled()).await;
    let failed = server
        .store()
        .delete_resource(&resource())
        .await
        .expect_err("cancelled every time");
    assert!(
        matches!(&failed, GraphError::Answered(answered) if *answered == said()),
        "{failed:?}"
    );
    assert_eq!(server.sent().len(), 8);
}

#[tokio::test(start_paused = true)]
async fn a_write_that_failed_for_another_cause_is_sent_once() {
    let server = Played::new(|_| {
        Reply::Answer(
            500,
            json!({
                "message": "Cannot access element because its enclosing transaction is closed and unbound",
                "Exception-Class": "java.lang.IllegalStateException",
                "exceptions": ["java.lang.IllegalStateException"],
            })
            .to_string(),
        )
    })
    .await;
    let failed = server
        .store()
        .delete_resource(&resource())
        .await
        .expect_err("failed");
    assert!(matches!(failed, GraphError::Answered(_)), "{failed:?}");
    assert_eq!(server.sent().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_write_the_server_took_and_never_answered_is_sent_once() {
    let server = Played::new(|_| Reply::HangUp).await;
    let failed = server
        .store()
        .delete_resource(&resource())
        .await
        .expect_err("never answered");
    assert!(matches!(failed, GraphError::Unreached(_)), "{failed:?}");
    assert_eq!(server.sent().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_statement_that_makes_the_indexes_is_sent_once_since_it_may_have_made_them() {
    let server = Played::new(|before| match before {
        // An answer, an empty graph's indexes, and how much it holds.
        0 => results(&[json!({"@type": "g:Int32", "@value": 0})]),
        1 => results(&[json!("[]")]),
        2 => results(&[json!({"@type": "g:Int64", "@value": 0})]),
        _ => cancelled(),
    })
    .await;
    let failed = server.store().connect().await.expect_err("cancelled");
    assert!(
        matches!(&failed, GraphError::Answered(answered) if *answered == said()),
        "{failed:?}"
    );
    let sent = server.sent();
    assert_eq!(sent.len(), 4);
    assert!(sent[3].contains("buildCompositeIndex"), "{}", sent[3]);
}
