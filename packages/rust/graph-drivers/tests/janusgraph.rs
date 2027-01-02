//! Which statements the JanusGraph store sends again, held against a
//! stand-in that plays its Gremlin server over real HTTP: one the server
//! cancelled, to break a deadlock or since it waited too long for a lock,
//! unless it may have written by then, and none that failed for another cause.

#![cfg(feature = "janusgraph")]

mod played;

use serde_json::{Value, json};
use xynolog::types::{JanusGraphConfig, ResourceId};
use xynolog_graph::store::{GraphDatabase, GraphError, GraphReader};
use xynolog_graph_drivers::gremlin::store::JanusGraphDatabase;

use played::{Played, Reply, Request};

/// What JanusGraph 1.2.0 answered a write of eight at once that its storage
/// cancelled to break a deadlock, and a write whose lock another transaction
/// held for longer than its storage waits, word for word, but for the stack
/// trace of each, which is left out.
const CANCELLED: [&str; 2] = [
    r#"{"message": "(JE 18.3.12) Deadlock was detected. Locker: \"863004966 170_gremlin-server-exec-8_Txn\" was chosen randomly as the victim.\nDB: graphindex. Timeout: 500ms.\nLocker: \"292984934 304_gremlin-server-exec-1_Txn\" waits for lock: 1829051455(LSN: 0x0/0x4f5c, requestType: WRITE).\nLocker: \"863004966 170_gremlin-server-exec-8_Txn\" owns lock: 1829051455(LSN: 0x0/0x4f5c, ownedType: null). Locker: \"863004966 170_gremlin-server-exec-8_Txn\" waits for lock: 1081948444(LSN: 0x0/0x55ba, requestType: WRITE).\n", "Exception-Class": "com.sleepycat.je.DeadlockException", "exceptions": ["com.sleepycat.je.DeadlockException"], "requestId": "97153d52-30a9-480f-9c00-bc59470f1992"}"#,
    r#"{"message": "(JE 18.3.12) Lock expired. Locker 1302444049 108_gremlin-server-exec-4_Txn: waited for lock on database=edgestore LockAddr:1094764096 LSN=0x0/0x2c35 type=WRITE grant=WAIT_NEW timeoutMillis=500 startTime=1798900305785 endTime=1798900306289\nOwners: [<LockInfo locker=\"120710939 107_gremlin-server-exec-8_Txn\" type=\"READ\"/>]\nWaiters: [<LockInfo locker=\"1302444049 108_gremlin-server-exec-4_Txn\" type=\"WRITE\"/>]\n", "Exception-Class": "com.sleepycat.je.LockTimeoutException", "exceptions": ["com.sleepycat.je.LockTimeoutException"], "requestId": "2b50e3a1-c815-4d45-9492-da791fe32695"}"#,
];

/// What the server answers a statement whose last traversal answered
/// `results`, each as typed GraphSON.
fn results(results: &[Value]) -> Reply {
    Reply::Answer(
        200,
        json!({"result": {"data": {"@type": "g:List", "@value": results}}}).to_string(),
    )
}

/// The store of the JanusGraph `server` plays.
fn store(server: &Played) -> JanusGraphDatabase {
    // reqwest's TLS, where another store's feature links it, takes the
    // process's provider, which a binary installs.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config: JanusGraphConfig = serde_json::from_value(
        json!({"type": "janusgraph", "host": "127.0.0.1", "port": server.port}),
    )
    .expect("a JanusGraph configuration");
    JanusGraphDatabase::new(&config).expect("a store")
}

/// The statements `server` was sent.
fn sent(server: &Played) -> Vec<String> {
    let statement = |request: &Request| {
        assert_eq!(request.line, "POST /gremlin HTTP/1.1");
        let body: Value = serde_json::from_str(&request.body).expect("a request");
        body["gremlin"].as_str().expect("a statement").to_owned()
    };
    server.requests().iter().map(statement).collect()
}

fn resource() -> ResourceId {
    ResourceId::new("res-1").expect("an id")
}

/// What JanusGraph said of the write it cancelled.
fn said(cancelled: &str) -> String {
    let cancelled: Value = serde_json::from_str(cancelled).expect("JSON");
    cancelled["message"].as_str().expect("a message").to_owned()
}

#[tokio::test(start_paused = true)]
async fn a_write_the_server_cancelled_is_sent_again() {
    for cancelled in CANCELLED {
        let server = Played::new(move |before, _| match before {
            0 | 1 => Reply::Answer(500, cancelled.to_owned()),
            _ => results(&[]),
        })
        .await;
        store(&server)
            .delete_resource(&resource())
            .await
            .expect("the write took");
        let statements = sent(&server);
        assert!(statements[0].contains("'res-1'"), "{}", statements[0]);
        assert_eq!(statements, vec![statements[0].clone(); 3]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_write_cancelled_every_time_is_given_up_after_eight_and_fails_by_what_the_server_said() {
    for cancelled in CANCELLED {
        let server = Played::new(move |_, _| Reply::Answer(500, cancelled.to_owned())).await;
        let failed = store(&server)
            .delete_resource(&resource())
            .await
            .expect_err("cancelled every time");
        assert!(
            matches!(&failed, GraphError::Answered(answered) if *answered == said(cancelled)),
            "{failed:?}"
        );
        assert_eq!(sent(&server).len(), 8);
    }
}

#[tokio::test(start_paused = true)]
async fn a_write_that_failed_for_another_cause_is_sent_once() {
    let server = Played::new(|_, _| {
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
    let failed = store(&server)
        .delete_resource(&resource())
        .await
        .expect_err("failed");
    assert!(matches!(failed, GraphError::Answered(_)), "{failed:?}");
    assert_eq!(sent(&server).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_write_the_server_took_and_never_answered_is_sent_once() {
    let server = Played::new(|_, _| Reply::HangUp).await;
    let failed = store(&server)
        .delete_resource(&resource())
        .await
        .expect_err("never answered");
    assert!(matches!(failed, GraphError::Unreached(_)), "{failed:?}");
    assert_eq!(sent(&server).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_statement_that_makes_the_indexes_is_sent_once_since_it_may_have_made_them() {
    for cancelled in CANCELLED {
        let server = Played::new(move |before, _| match before {
            // An answer, an empty graph's indexes, and how much it holds.
            0 => results(&[json!({"@type": "g:Int32", "@value": 0})]),
            1 => results(&[json!("[]")]),
            2 => results(&[json!({"@type": "g:Int64", "@value": 0})]),
            _ => Reply::Answer(500, cancelled.to_owned()),
        })
        .await;
        let failed = store(&server).connect().await.expect_err("cancelled");
        assert!(
            matches!(&failed, GraphError::Answered(answered) if *answered == said(cancelled)),
            "{failed:?}"
        );
        let statements = sent(&server);
        assert_eq!(statements.len(), 4);
        assert!(
            statements[3].contains("buildCompositeIndex"),
            "{}",
            statements[3]
        );
    }
}
