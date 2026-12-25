//! What a cancellation, a failure and the dead-worker sweep make of a job's
//! record (protocol/contract/JOBS.md § The state machine), and what each
//! writes as the time its worker was last heard of.

use serde_json::{Value, json};
use std::time::Duration;
use xynolog::testing::as_id;
use xynolog::types::{FailureClass, JobConclusion, JobRecord, UserId};
use xynolog_dispatcher_handlers::queue::{CancelRequest, Checkpoint, FailOutcome};
use xynolog_dispatcher_handlers::transitions::{
    Transition, cancel_requested, cancelled, failed, is_silent, swept,
};

const ALICE: &str = "did:web:example.org:users:alice";
const BOB: &str = "did:web:example.org:users:bob";
const LONG_AGO: &str = "2026-10-07T00:00:02.000Z";
const STALE: Duration = Duration::from_secs(600);

/// `job-1`'s record: in `status`, with what that status states, on its
/// `retry_count`th of two retries, last written long ago.
fn record(status: &str, retry_count: u64, more: Value) -> JobRecord {
    let mut job = json!({
        "status": status,
        "metadata": {
            "id": "job-1",
            "type": "mark",
            "userId": ALICE,
            "created": "2026-10-07T00:00:00.000Z",
            "retryCount": retry_count,
            "maxRetries": 2,
        },
        "params": { "resourceId": "res-1", "motivation": "highlighting" },
    });
    for (key, value) in more.as_object().expect("an object") {
        job[key] = value.clone();
    }
    serde_json::from_value(json!({ "job": job, "lastProgressAt": LONG_AGO })).expect("a record")
}

fn pending() -> JobRecord {
    record("pending", 0, json!({}))
}

fn running(retry_count: u64, cancel_requested_by: Option<&str>) -> JobRecord {
    let mut more = json!({
        "startedAt": "2026-10-07T00:00:01.000Z",
        "progress": { "percentage": 50, "stage": "analyzing" },
    });
    if let Some(user) = cancel_requested_by {
        more["cancelRequestedBy"] = json!(user);
    }
    record("running", retry_count, more)
}

fn ended() -> [JobRecord; 3] {
    let at = json!({
        "startedAt": "2026-10-07T00:00:01.000Z", "completedAt": "2026-10-07T00:00:02.000Z",
    });
    let (mut complete, mut failed) = (at.clone(), at.clone());
    complete["result"] = json!({});
    failed["error"] = json!("it broke");
    [
        record("complete", 0, complete),
        record("failed", 0, failed),
        record("cancelled", 0, at),
    ]
}

fn by(user: &str) -> UserId {
    as_id(user)
}

/// The job `transition` writes over `before`, as JSON, with the time it
/// states as its end left out where it is a time of now; whether the time its
/// worker was last heard of is now; and the answer. Nothing is written by a
/// transition that keeps the record.
fn applied<T>(before: JobRecord, transition: Transition<T>) -> (Option<(Value, bool)>, T) {
    let is_now = |time: &str| {
        let time: jiff::Timestamp = time.parse().expect("a time");
        Duration::try_from(jiff::Timestamp::now() - time).expect("a time that has been")
            < Duration::from_secs(60)
    };
    let (written, answer) = transition.over(before);
    let written = written.map(|record| {
        let mut job = json!(record.job);
        if let Some(ended) = job.get("completedAt").and_then(Value::as_str) {
            assert!(is_now(ended), "a job ends when it is written: {ended}");
            job.as_object_mut().expect("a job").remove("completedAt");
        }
        (job, is_now(&record.last_progress_at))
    });
    (written, answer)
}

/// What a job of `before` is once it is cancelled, `more` with it.
fn as_cancelled(before: &JobRecord, more: Value) -> Value {
    let before = json!(before.job);
    let mut job = json!({
        "status": "cancelled", "metadata": before["metadata"], "params": before["params"],
    });
    for (key, value) in more.as_object().expect("an object") {
        job[key] = value.clone();
    }
    job
}

#[test]
fn a_pending_job_a_user_asks_to_cancel_is_cancelled_by_them() {
    let before = pending();
    let transition = cancel_requested(&before.job, &by(BOB));
    let (written, answer) = applied(before.clone(), transition);
    assert_eq!(
        written,
        Some((as_cancelled(&before, json!({ "cancelledBy": BOB })), true))
    );
    let CancelRequest::Cancelled(cancelled) = answer else {
        panic!("a pending job is cancelled: {answer:?}");
    };
    assert_eq!(cancelled.cancelled_by, Some(by(BOB)));
}

/// Its worker did not write that, so it is no sign that the worker lives.
#[test]
fn a_running_jobs_record_keeps_who_first_asked_to_cancel_it_and_when_its_worker_was_heard_of() {
    let before = running(0, None);
    let transition = cancel_requested(&before.job, &by(BOB));
    let (written, answer) = applied(before.clone(), transition);
    let mut noted = json!(before.job);
    noted["cancelRequestedBy"] = json!(BOB);
    assert_eq!(
        (written, answer),
        (Some((noted, false)), CancelRequest::Accepted)
    );

    let asked_before = running(0, Some(BOB));
    let transition = cancel_requested(&asked_before.job, &by(ALICE));
    assert_eq!(
        applied(asked_before, transition),
        (None, CancelRequest::Accepted)
    );
}

#[test]
fn a_job_that_has_ended_is_left_as_it_is() {
    for before in ended() {
        let record = || before.clone();
        assert_eq!(
            applied(record(), cancel_requested(&before.job, &by(BOB))),
            (None, CancelRequest::NotOpen)
        );
        assert_eq!(applied(record(), cancelled(&before.job)), (None, None));
        assert_eq!(
            applied(
                record(),
                failed(&before.job, "it broke", &Checkpoint::default(), None)
            ),
            (None, None)
        );
        assert_eq!(
            applied(record(), swept(&before, STALE, "gone")),
            (None, None)
        );
    }
}

#[test]
fn a_job_its_worker_stopped_was_cancelled_by_whoever_asked_when_that_is_known() {
    for (before, more) in [
        (pending(), json!({})),
        (
            running(0, None),
            json!({ "startedAt": "2026-10-07T00:00:01.000Z" }),
        ),
        (
            running(0, Some(BOB)),
            json!({ "startedAt": "2026-10-07T00:00:01.000Z", "cancelledBy": BOB }),
        ),
    ] {
        let (written, answer) = applied(before.clone(), cancelled(&before.job));
        assert_eq!(written, Some((as_cancelled(&before, more.clone()), true)));
        let answer = answer.expect("an open job is cancelled");
        assert_eq!(json!(answer.cancelled_by), more["cancelledBy"]);
    }
}

/// A retry is another attempt: what was asked, begun, done and reported of
/// the last is not said of it.
#[test]
fn a_job_that_is_retried_forgets_the_attempt_that_failed() {
    let before = running(0, Some(BOB));
    let transition = failed(
        &before.job,
        "it broke",
        &Checkpoint::default(),
        Some(FailureClass::Transient),
    );
    let (written, answer) = applied(before.clone(), transition);
    let mut retried = json!(pending().job);
    retried["metadata"]["retryCount"] = json!(1);
    assert_eq!(
        (written, answer),
        (Some((retried, true)), Some(FailOutcome::Retried))
    );
}

#[test]
fn only_a_running_job_whose_worker_has_said_nothing_for_long_enough_is_silent() {
    assert!(is_silent(&running(0, None), STALE));
    assert!(!is_silent(&pending(), STALE));
    assert!(ended().iter().all(|record| !is_silent(record, STALE)));

    let mut heard_of = running(0, None);
    heard_of.last_progress_at = xynolog_dispatcher_handlers::clock::now();
    assert!(!is_silent(&heard_of, STALE));
    assert_eq!(
        applied(heard_of.clone(), swept(&heard_of, STALE, "gone")),
        (None, None)
    );
}

/// Attempts are counted from 1, and the last is the one its retries run out
/// at.
#[test]
fn a_silent_workers_job_is_retried_until_its_retries_run_out_and_each_time_that_is_said() {
    for (retry_count, outcome, status) in [
        (0, FailOutcome::Retried, "pending"),
        (1, FailOutcome::Retried, "pending"),
        (2, FailOutcome::Failed, "failed"),
    ] {
        let before = running(retry_count, Some(BOB));
        let transition = swept(&before, STALE, "gone");
        let (written, answer) = applied(before.clone(), transition);
        let (written, heard_of) = written.expect("a silent worker's job is written");
        assert_eq!(
            (&written["status"], heard_of),
            (&json!(status), true),
            "{written}"
        );
        assert_eq!(written.get("cancelRequestedBy"), None);
        let (ended, conclusion) = answer.expect("and it is said");
        assert_eq!(ended, outcome);
        assert_eq!(
            said(&conclusion),
            json!({
                "outcome": "failed",
                "jobId": "job-1",
                "jobType": "mark",
                "resourceId": "res-1",
                "requester": ALICE,
                "attempt": retry_count + 1,
                "error": "gone",
                "failureClass": "transient",
                "willRetry": outcome == FailOutcome::Retried,
            })
        );
    }
}

fn said(conclusion: &JobConclusion) -> Value {
    json!(conclusion)
}
