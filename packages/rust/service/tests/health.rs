//! The health endpoint: `GET /health`, and nothing else.
//!
//! Each service's page of protocol/contract states what its endpoint says.
//! Here is how any of them is asked and answered. The endpoint is HTTP
//! written out by hand, so each request here is written out by hand too. That
//! a connection that does not finish its request's head in ten seconds is
//! closed is shown beside the endpoint, on a connection of memory: a paused
//! clock moves on by itself while the runtime waits on a socket.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use xynolog_service::health::{Serving, bind_health};

fn said() -> Value {
    json!({
        "status": "ok",
        "did": "did:web:example.org:agents:worker",
        "engines": [{"provider": "ollama", "model": "gemma2:27b", "jobsCompleted": 0}],
    })
}

/// An endpoint on any port that has been told to serve.
fn serve_health(health: impl Fn() -> Value + Send + Sync + 'static) -> Serving {
    bind_health(0, health)
        .expect("a port is taken")
        .serve()
        .expect("the endpoint serves")
}

/// What the endpoint answers `request` with: its status line, its headers,
/// and its body. The connection is read to its end.
async fn asked(port: u16, request: &[u8]) -> (String, BTreeMap<String, String>, Vec<u8>) {
    let mut connection = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("the endpoint is connected to");
    connection
        .write_all(request)
        .await
        .expect("the request is written");
    let mut answer = Vec::new();
    connection
        .read_to_end(&mut answer)
        .await
        .expect("the answer is read");
    let end = answer
        .windows(4)
        .position(|four| four == b"\r\n\r\n")
        .expect("an answer's head ends");
    let head = String::from_utf8(answer[..end].to_vec()).expect("a head is ASCII");
    let mut lines = head.split("\r\n");
    let status = lines.next().expect("a status line").to_owned();
    let headers = lines
        .map(|line| {
            let (name, value) = line.split_once(": ").expect("a header");
            (name.to_lowercase(), value.to_owned())
        })
        .collect();
    (status, headers, answer[end + 4..].to_vec())
}

fn get(path: &str) -> Vec<u8> {
    format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").into_bytes()
}

fn json_of(body: &[u8]) -> Value {
    serde_json::from_slice(body).expect("the body is JSON")
}

#[tokio::test]
async fn get_health_is_answered_200_with_what_the_service_says_as_json() {
    let serving = serve_health(said);
    let (status, headers, body) = asked(serving.port(), &get("/health")).await;
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(headers["content-length"], body.len().to_string());
    assert_eq!(headers["connection"], "close");
    assert_eq!(json_of(&body), said());
    serving.close().await;
}

#[tokio::test]
async fn each_request_is_answered_with_what_the_service_says_then() {
    let completed = Arc::new(AtomicU64::new(0));
    let serving = serve_health({
        let completed = completed.clone();
        move || json!({"status": "ok", "jobsCompleted": completed.load(Ordering::SeqCst)})
    });
    let (_, _, body) = asked(serving.port(), &get("/health")).await;
    assert_eq!(json_of(&body), json!({"status": "ok", "jobsCompleted": 0}));
    completed.store(3, Ordering::SeqCst);
    let (_, _, body) = asked(serving.port(), &get("/health")).await;
    assert_eq!(json_of(&body), json!({"status": "ok", "jobsCompleted": 3}));
    serving.close().await;
}

#[tokio::test]
async fn the_path_is_matched_without_its_query_string() {
    for path in ["/health?probe=1", "/health?", "/health?a=b&c=/health/x"] {
        let serving = serve_health(said);
        let (status, _, body) = asked(serving.port(), &get(path)).await;
        assert_eq!(status, "HTTP/1.1 200 OK", "{path}");
        assert_eq!(json_of(&body), said(), "{path}");
        serving.close().await;
    }
}

#[tokio::test]
async fn anything_else_is_answered_404_with_no_body() {
    for request_line in [
        "GET / HTTP/1.1",
        "GET /health/ HTTP/1.1",
        "GET /healthz HTTP/1.1",
        "GET /healthz?probe=1 HTTP/1.1",
        "GET /api/health HTTP/1.1",
        "GET /HEALTH HTTP/1.1",
        "POST /health HTTP/1.1",
        "HEAD /health HTTP/1.1",
        "PUT /health HTTP/1.1",
        "DELETE /health HTTP/1.1",
        "OPTIONS /health HTTP/1.1",
        "get /health HTTP/1.1",
        "GET /health",
        "nonsense",
        "",
    ] {
        let serving = serve_health(|| {
            panic!("the service is asked nothing for a request it does not answer")
        });
        let request = format!("{request_line}\r\nHost: 127.0.0.1\r\n\r\n");
        let (status, headers, body) = asked(serving.port(), request.as_bytes()).await;
        assert_eq!(status, "HTTP/1.1 404 Not Found", "{request_line:?}");
        assert_eq!(headers["content-length"], "0", "{request_line:?}");
        assert!(!headers.contains_key("content-type"), "{request_line:?}");
        assert!(body.is_empty(), "{request_line:?}");
        serving.close().await;
    }
}

#[tokio::test]
async fn a_connection_that_sends_no_request_is_answered_nothing_and_the_next_is_answered() {
    let serving = serve_health(said);
    let mut left = TcpStream::connect(("127.0.0.1", serving.port()))
        .await
        .expect("the endpoint is connected to");
    left.write_all(b"GET /health HTTP/1.1\r\n")
        .await
        .expect("part of a request is written");
    left.shutdown().await.expect("the connection is ended");
    drop(left);
    let (status, _, _) = asked(serving.port(), &get("/health")).await;
    assert_eq!(status, "HTTP/1.1 200 OK");
    serving.close().await;
}

#[tokio::test]
async fn a_port_something_else_listens_on_is_refused() {
    let holder = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port is held");
    let port = holder.local_addr().expect("the held port").port();
    let refused = bind_health(port, said)
        .err()
        .expect("a port something else listens on is refused");
    assert_eq!(refused.kind(), ErrorKind::AddrInUse, "{refused}");
}

/// Its port is held past its closing: let go, it could be another test's by
/// the time it is asked, and answer.
#[cfg(feature = "testing")]
#[tokio::test]
async fn once_closed_it_answers_no_more() {
    let port = xynolog_service::testing::process::held_port();
    let serving = bind_health(port, said)
        .expect("the port held for it is taken")
        .serve()
        .expect("the endpoint serves");
    let (status, _, _) = asked(port, &get("/health")).await;
    assert_eq!(status, "HTTP/1.1 200 OK");
    serving.close().await;
    let refused = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect_err("nothing listens");
    assert_eq!(refused.kind(), ErrorKind::ConnectionRefused, "{refused}");
}

#[tokio::test]
async fn an_endpoint_that_has_taken_its_port_answers_nothing_until_it_is_told_to_serve() {
    let bound = bind_health(0, said).expect("a port is taken");
    let port = bound.port();
    // Nothing listens yet: a request is refused where it connects, and waits for no answer.
    let refused = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect_err("nothing listens yet");
    assert_eq!(refused.kind(), ErrorKind::ConnectionRefused, "{refused}");
    let serving = bound.serve().expect("the endpoint serves");
    let (status, _, _) = asked(port, &get("/health")).await;
    assert_eq!(status, "HTTP/1.1 200 OK");
    serving.close().await;
}
