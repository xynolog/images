//! Cancelling a job below the bus (protocol/contract/JOBS.md
//! § `job:cancel-requested`, § `job:cancel`, § `job:conclude`): whether the
//! queue acted on the job is what a request is answered with, and that a job
//! is cancelled is said, and by whoever asked for it.

mod support;

use serde_json::{Value, json};
use support::Held;
use xynolog::service_texts::dispatcher_messages_refusals_cancel_without_user;
use xynolog::types::Job;
use xynolog_dispatcher_handlers::handlers::Reply;

const ALICE: &str = "did:web:example.org:users:alice";
const BOB: &str = "did:web:example.org:users:bob";

/// Alice's job `job-1`, in `status`, with what that status states of it.
fn job(status: &str, more: Value) -> Job {
    let mut job = json!({
        "status": status,
        "metadata": {
            "id": "job-1",
            "type": "mark",
            "userId": ALICE,
            "created": "2026-10-07T00:00:00.000Z",
            "revision": 1,
            "retryCount": 0,
            "maxRetries": 1,
        },
        "params": { "resourceId": "res-1" },
    });
    for (key, value) in more.as_object().expect("an object") {
        job[key] = value.clone();
    }
    serde_json::from_value(job).expect("a job")
}

fn pending() -> Job {
    job("pending", json!({}))
}

/// `job-1` running, and by whom its record says a cancel was asked for.
fn running(asked_by: Option<&str>) -> Job {
    let mut more = json!({ "startedAt": "2026-10-07T00:00:01.000Z", "progress": {} });
    if let Some(user) = asked_by {
        more["cancelRequestedBy"] = json!(user);
    }
    job("running", more)
}

/// `job-1`, however it ended.
fn ended() -> [Job; 3] {
    let at = |more: Value| {
        let mut ended = json!({
            "startedAt": "2026-10-07T00:00:01.000Z", "completedAt": "2026-10-07T00:00:02.000Z",
        });
        for (key, value) in more.as_object().expect("an object") {
            ended[key] = value.clone();
        }
        ended
    };
    [
        job("complete", at(json!({ "result": {} }))),
        job("failed", at(json!({ "error": "it broke" }))),
        job("cancelled", at(json!({}))),
    ]
}

/// The replies, each as its channel, its payload and what it answers.
fn said(replies: Vec<Reply>) -> Vec<(&'static str, Value, Option<String>)> {
    replies
        .into_iter()
        .map(|reply| {
            (
                reply.channel,
                Value::Object(reply.payload),
                reply.correlation_id,
            )
        })
        .collect()
}

/// What Bob is answered when he asks for `job-1` to be cancelled.
async fn asked_by_bob(held: Held) -> Vec<(&'static str, Value, Option<String>)> {
    let request = json!({ "jobId": "job-1", "_userId": BOB });
    let (replies, asked) = support::handled(held, "job:cancel-requested", request).await;
    assert_eq!(asked, [format!("cancel job-1 for {BOB}")]);
    said(replies)
}

/// What is said when a worker says it stopped `job-1`.
async fn stopped(held: Held) -> Vec<(&'static str, Value, Option<String>)> {
    let stopped = json!({ "jobId": "job-1", "resourceId": "res-1", "jobType": "mark", "_userId": "did:web:example.org:agents:worker" });
    let (replies, asked) = support::handled(held, "job:cancel", stopped).await;
    assert_eq!(asked, ["cancel job-1"]);
    said(replies)
}

/// The answer to a request: whether the queue acted on the job.
fn acted(cancelled: bool) -> (&'static str, Value, Option<String>) {
    (
        "job:cancel-ok",
        json!({ "response": { "cancelled": cancelled } }),
        Some("c1".to_owned()),
    )
}

fn failed(message: &str) -> (&'static str, Value, Option<String>) {
    (
        "job:cancel-failed",
        json!({ "message": message }),
        Some("c1".to_owned()),
    )
}

/// The word that Alice's `job-1` was cancelled, which answers nobody.
fn concluded(cancelled_by: Option<&str>) -> (&'static str, Value, Option<String>) {
    let mut conclusion = json!({
        "outcome": "cancelled",
        "jobId": "job-1",
        "jobType": "mark",
        "resourceId": "res-1",
        "requester": ALICE,
    });
    if let Some(user) = cancelled_by {
        conclusion["cancelledBy"] = json!(user);
    }
    ("job:conclude", conclusion, None)
}

#[tokio::test]
async fn a_cancel_request_is_answered_with_whether_the_queue_acted_on_the_job() {
    assert_eq!(asked_by_bob(Ok(vec![])).await, [acted(false)]);
    for ended in ended() {
        assert_eq!(asked_by_bob(Ok(vec![ended])).await, [acted(false)]);
    }

    // A pending job is cancelled now, by whoever asked.
    assert_eq!(
        asked_by_bob(Ok(vec![pending()])).await,
        [acted(true), concluded(Some(BOB))]
    );

    // A running one is its worker's to stop, whoever asked before.
    for asked_before in [None, Some(ALICE)] {
        assert_eq!(
            asked_by_bob(Ok(vec![running(asked_before)])).await,
            [acted(true)]
        );
    }
}

#[tokio::test]
async fn a_cancel_request_the_queue_cannot_serve_fails_with_what_the_queue_says() {
    assert_eq!(
        asked_by_bob(Err("the broker is away")).await,
        [failed("the broker is away")]
    );
}

/// The gateway names who asks on every request. One that names nobody is
/// refused, whatever job it names, and the queue is not asked.
#[tokio::test]
async fn a_cancel_request_that_does_not_say_who_asks_is_refused_before_the_queue_is_asked() {
    for held in [vec![], vec![pending()], vec![running(None)]] {
        let request = json!({ "jobId": "job-1" });
        let (replies, asked) = support::handled(Ok(held), "job:cancel-requested", request).await;
        assert_eq!(
            said(replies),
            [failed(&dispatcher_messages_refusals_cancel_without_user())]
        );
        assert_eq!(asked, [] as [&str; 0]);
    }
}

/// A worker says that it stopped a job, not who asked it to: that is what the
/// job's record says, and where it says nothing the word names nobody.
#[tokio::test]
async fn a_job_its_worker_stopped_is_cancelled_by_whoever_its_record_says_asked() {
    assert_eq!(
        stopped(Ok(vec![running(Some(BOB))])).await,
        [concluded(Some(BOB))]
    );
    assert_eq!(stopped(Ok(vec![running(None)])).await, [concluded(None)]);
    assert_eq!(stopped(Ok(vec![pending()])).await, [concluded(None)]);
}

#[tokio::test]
async fn a_worker_that_stops_a_job_that_is_not_open_is_not_answered_and_nothing_is_said() {
    assert_eq!(stopped(Ok(vec![])).await, []);
    for ended in ended() {
        assert_eq!(stopped(Ok(vec![ended])).await, []);
    }
    assert_eq!(stopped(Err("the broker is away")).await, []);
}
