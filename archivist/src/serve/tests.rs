use super::serve;
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::routing::post;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, oneshot};

/// Send `request` to `listener` and close the connection, before anything is
/// served there: all of it, its end among it, is there to be read at once.
async fn send_and_leave(listener: &TcpListener, request: &str) {
    let address = listener.local_addr().expect("the listener has an address");
    let mut caller = TcpStream::connect(address)
        .await
        .expect("the listener is reached");
    caller
        .write_all(request.as_bytes())
        .await
        .expect("the request is sent");
}

#[tokio::test]
async fn a_request_whose_caller_has_gone_is_handled_to_its_end_and_a_stop_waits_for_it() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("it listens");
    send_and_leave(
        &listener,
        "POST / HTTP/1.1\r\nhost: archivist\r\ncontent-length: 5\r\n\r\nwhole",
    )
    .await;

    let (told, mut heard) = mpsc::unbounded_channel();
    let go_on = Arc::new(Notify::new());
    let held = go_on.clone();
    let handler = move |body: Bytes| async move {
        told.send(body).expect("the test is listening");
        held.notified().await;
        told.send(Bytes::from_static(b"done"))
            .expect("the test is listening");
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let mut serving = tokio::spawn(serve(
        listener,
        Router::new().route("/", post(handler)),
        async move { stopped.await.expect("the test says when to stop") },
    ));

    assert_eq!(heard.recv().await.expect("it is handled"), "whole");
    stop.send(()).expect("it is serving");
    let early = tokio::time::timeout(Duration::from_millis(50), &mut serving).await;
    assert!(early.is_err(), "it does not return while one is handled");
    go_on.notify_one();
    serving.await.expect("it returns");
    assert_eq!(heard.try_recv().expect("it was handled first"), "done");
}

#[tokio::test]
async fn a_request_cut_off_is_not_taken_for_a_whole_one() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("it listens");
    send_and_leave(
        &listener,
        "POST / HTTP/1.1\r\nhost: archivist\r\ncontent-length: 5\r\n\r\nwho",
    )
    .await;

    let (told, mut heard) = mpsc::unbounded_channel();
    let handler = move |body: Result<Bytes, BytesRejection>| async move {
        told.send(body.is_err()).expect("the test is listening");
    };
    let serving = tokio::spawn(serve(
        listener,
        Router::new().route("/", post(handler)),
        std::future::pending(),
    ));
    assert!(heard.recv().await.expect("it is handled"), "it is refused");
    serving.abort();
}
