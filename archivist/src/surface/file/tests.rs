use super::{Answer, answer, served};
use crate::serve::serve;
use axum::Router;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::routing::get;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use xynolog_logging::testing::{logged_by, logging};

fn asked(range: &'static str) -> HeaderMap {
    HeaderMap::from_iter([(header::RANGE, HeaderValue::from_static(range))])
}

#[test]
fn a_range_is_answered_with_the_bytes_there_are_of_it() {
    for (range, from, to) in [
        ("bytes=0-0", 0, 0),
        ("bytes=2-5", 2, 5),
        ("bytes=2-", 2, 9),
        ("bytes=9-", 9, 9),
        ("bytes=2-99999999999999999999999", 2, 9),
        ("bytes=-3", 7, 9),
        ("bytes=-99999999999999999999999", 0, 9),
        ("BYTES=002-0005", 2, 5),
    ] {
        assert_eq!(
            answer(&asked(range), 10),
            Answer::Part { from, to },
            "{range}"
        );
    }
}

#[test]
fn a_range_that_holds_no_byte_is_not_satisfiable() {
    for range in [
        "bytes=10-",
        "bytes=10-12",
        "bytes=-0",
        "bytes=88888888888888888888888-99999999999999999999999",
    ] {
        assert_eq!(answer(&asked(range), 10), Answer::NotSatisfiable, "{range}");
    }
}

#[test]
fn what_is_not_one_range_is_answered_with_the_whole() {
    for range in [
        "bytes",
        "bytes=",
        "bytes=-",
        "bytes=5",
        "bytes=5-2",
        "bytes=99999999999999999999999-88888888888888888888888",
        "bytes=0-1,4-5",
        "bytes= 0-1",
        "bytes=0-1 ",
        "bytes=+0-1",
        "bytes=0x0-0x1",
        "bytes=--1",
        "lines=0-1",
    ] {
        assert_eq!(answer(&asked(range), 10), Answer::Whole, "{range}");
    }
    let mut twice = asked("bytes=0-1");
    twice.append(header::RANGE, HeaderValue::from_static("bytes=4-5"));
    assert_eq!(answer(&twice, 10), Answer::Whole);
}

#[test]
fn a_validator_or_no_bytes_at_all_is_answered_with_the_whole() {
    let mut validated = asked("bytes=0-1");
    validated.insert(header::IF_RANGE, HeaderValue::from_static("\"a\""));
    assert_eq!(answer(&validated, 10), Answer::Whole);
    assert_eq!(answer(&asked("bytes=0-1"), 0), Answer::Whole);
    assert_eq!(answer(&HeaderMap::new(), 10), Answer::Whole);
}

#[tokio::test]
async fn a_file_cut_short_as_it_is_read_ends_the_answer_before_its_length() {
    const LENGTH: usize = 64 * 1024 * 1024;
    logging();
    let path = std::env::temp_dir().join(format!("xynolog-file-{}", uuid::Uuid::new_v4()));
    let file = std::fs::File::create(&path).expect("the file is made");
    file.set_len(LENGTH as u64).expect("the file has a length");

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("it listens");
    let address = listener.local_addr().expect("the listener has an address");
    let of = path.clone();
    let read = move || async move {
        served("res-1", of, "video/mp4", &HeaderMap::new())
            .await
            .expect("the file is opened")
    };
    tokio::spawn(serve(
        listener,
        Router::new().route("/", get(read)),
        std::future::pending(),
    ));
    let mut reader = TcpStream::connect(address).await.expect("it is reached");
    reader
        .write_all(b"GET / HTTP/1.1\r\nhost: archivist\r\n\r\n")
        .await
        .expect("the read is sent");
    let mut answer = vec![0u8; 1024];
    let first = reader.read(&mut answer).await.expect("the answer begins");
    let begun = String::from_utf8_lossy(&answer[..first]).into_owned();
    assert!(
        begun.contains(&format!("content-length: {LENGTH}\r\n")),
        "{begun}"
    );

    file.set_len(0).expect("the file is cut short");
    let mut rest = Vec::new();
    // Closed, or reset: either way before the length it stated.
    let _ = tokio::time::timeout(Duration::from_secs(20), reader.read_to_end(&mut rest))
        .await
        .expect("the connection is closed");
    std::fs::remove_file(&path).expect("the file is removed");
    assert!(rest.len() < LENGTH - first, "{} bytes came", rest.len());
}

#[test]
fn a_file_cut_short_as_it_is_read_is_logged_once_with_its_resource() {
    let lines = logged_by(
        "surface::file::tests::a_file_cut_short_as_it_is_read_ends_the_answer_before_its_length",
    );
    let [line] = lines.as_slice() else {
        panic!("one line is logged: {lines:?}")
    };
    assert_eq!(line["level"], "error");
    assert_eq!(line["message"], "Content read failed");
    assert_eq!(line["resourceId"], "res-1");
    let why = line["error"].as_str().expect("it says why");
    assert!(why.ends_with(" bytes early"), "{why}");
}

#[tokio::test]
async fn a_media_type_that_cannot_be_stated_is_a_read_that_fails() {
    let path = std::env::temp_dir().join(format!("xynolog-file-{}", uuid::Uuid::new_v4()));
    std::fs::write(&path, "a text").expect("the file is made");
    let read = served("res-1", path.clone(), "text/plain\n", &HeaderMap::new()).await;
    std::fs::remove_file(&path).expect("the file is removed");
    assert!(read.is_err());
}
