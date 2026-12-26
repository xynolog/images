//! What each change makes of a job's record (protocol/contract/JOBS.md § The
//! state machine): how many times it has been written, what it writes as the
//! time its worker was last heard of, and whether everyone is told of it.

use serde_json::{Value, json};
use std::time::Duration;
use xynolog::testing::as_id;
use xynolog::types::{
    FailureClass, JobConclusion, JobProgress, JobRecord, JobStoredProgress, JobStoredResult, UserId,
};
use xynolog_dispatcher_handlers::queue::{CancelRequest, Checkpoint, FailOutcome};
use xynolog_dispatcher_handlers::transitions::{
    Transition, cancel_requested, cancelled, checkpointed, claimed, completed, failed, is_silent,
    progressed, swept, written_over,
};

const ALICE: &str = "did:web:example.org:users:alice";
const BOB: &str = "did:web:example.org:users:bob";
const LONG_AGO: &str = "2026-10-07T00:00:02.000Z";
const STALE: Duration = Duration::from_secs(600);

/// How many times `job-1` has been written.
const REVISION: u64 = 4;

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
            "revision": REVISION,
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
/// transition that keeps the record. What is written is one revision on, and
/// everyone is told.
fn applied<T>(
    before: &JobRecord,
    transition: impl FnOnce(&JobRecord) -> Transition<T>,
) -> (Option<(Value, bool)>, T) {
    let is_now = |time: &str| {
        let time: jiff::Timestamp = time.parse().expect("a time");
        Duration::try_from(jiff::Timestamp::now() - time).expect("a time that has been")
            < Duration::from_secs(60)
    };
    let (change, answer) = written_over(before.clone(), transition);
    let written = change.map(|change| {
        assert!(change.announced);
        let mut job = json!(change.record.job);
        if let Some(ended) = job.get("completedAt").and_then(Value::as_str) {
            assert!(is_now(ended), "a job ends when it is written: {ended}");
            job.as_object_mut().expect("a job").remove("completedAt");
        }
        (job, is_now(&change.record.last_progress_at))
    });
    (written, answer)
}

/// `job`, as JSON, one revision on.
fn next(job: &impl serde::Serialize) -> Value {
    let mut job = json!(job);
    job["metadata"]["revision"] = json!(REVISION + 1);
    job
}

/// What a job of `before` is once it is cancelled, `more` with it.
fn as_cancelled(before: &JobRecord, more: Value) -> Value {
    let before = next(&before.job);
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
    let (written, answer) = applied(&before, |record| cancel_requested(&record.job, &by(BOB)));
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
    let (written, answer) = applied(&before, |record| cancel_requested(&record.job, &by(BOB)));
    let mut noted = next(&before.job);
    noted["cancelRequestedBy"] = json!(BOB);
    assert_eq!(
        (written, answer),
        (Some((noted, false)), CancelRequest::Accepted)
    );

    let asked_before = running(0, Some(BOB));
    assert_eq!(
        applied(&asked_before, |record| cancel_requested(
            &record.job,
            &by(ALICE)
        )),
        (None, CancelRequest::Accepted)
    );
}

#[test]
fn a_job_that_has_ended_is_left_as_it_is() {
    let nothing = Checkpoint::default();
    for before in ended() {
        assert_eq!(
            applied(&before, |record| cancel_requested(&record.job, &by(BOB))),
            (None, CancelRequest::NotOpen)
        );
        assert_eq!(
            applied(&before, |record| cancelled(&record.job)),
            (None, None)
        );
        assert_eq!(
            applied(&before, |record| failed(
                &record.job,
                "it broke",
                &nothing,
                None
            )),
            (None, None)
        );
        assert_eq!(
            applied(&before, |record| swept(record, STALE, "gone")),
            (None, None)
        );
        assert_eq!(
            applied(&before, |record| claimed(&record.job)),
            (None, None)
        );
        assert_eq!(
            applied(&before, |record| completed(&record.job, &found_two())),
            (None, false)
        );
        assert_eq!(
            applied(&before, |record| progressed(&record.job, &halfway())),
            (None, ())
        );
        assert_eq!(
            applied(&before, |record| checkpointed(&record.job, &nothing)),
            (None, ())
        );
    }
}

fn found_two() -> JobStoredResult {
    serde_json::from_value(json!({ "found": 2, "persisted": 2 })).expect("a result")
}

fn halfway() -> JobStoredProgress {
    JobStoredProgress::JobProgress(JobProgress::new(50.0))
}

/// What a claim hands over is the job as it was written, its revision too: it
/// is what everyone is told.
#[test]
fn a_claimed_job_is_handed_over_as_it_is_written() {
    let (written, answer) = applied(&pending(), |record| claimed(&record.job));
    let (written, heard_of) = written.expect("a pending job is claimed");
    assert!(heard_of);
    assert_eq!(json!(answer.expect("and handed over")), written);
    assert_eq!(
        (&written["status"], &written["metadata"]["revision"]),
        (&json!("running"), &json!(REVISION + 1))
    );
    assert_eq!(
        applied(&running(0, None), |record| claimed(&record.job)),
        (None, None)
    );
}

#[test]
fn only_a_running_job_completes_and_records_its_progress() {
    let before = running(0, Some(BOB));
    let mut done = next(&before.job);
    let job = done.as_object_mut().expect("a job");
    job.remove("progress");
    job.remove("cancelRequestedBy");
    job.insert("status".to_owned(), json!("complete"));
    job.insert("result".to_owned(), json!(found_two()));
    assert_eq!(
        applied(&before, |record| completed(&record.job, &found_two())),
        (Some((done, true)), true)
    );

    let mut further = next(&before.job);
    further["progress"] = json!(halfway());
    assert_eq!(
        applied(&before, |record| progressed(&record.job, &halfway())),
        (Some((further, true)), ())
    );

    assert_eq!(
        applied(&pending(), |record| completed(&record.job, &found_two())),
        (None, false)
    );
    assert_eq!(
        applied(&pending(), |record| progressed(&record.job, &halfway())),
        (None, ())
    );
}

/// It is written as every change is, and is a sign that the worker lives.
#[test]
fn a_checkpoint_is_the_one_change_nobody_is_told_of() {
    let checkpoint = Checkpoint {
        completed_units: vec!["Person".to_owned()],
        unit_cursors: None,
    };
    let before = running(0, None);
    let (change, ()) = written_over(before.clone(), |record| {
        checkpointed(&record.job, &checkpoint)
    });
    let change = change.expect("a checkpoint is written");
    let mut held = next(&before.job);
    held["metadata"]["completedUnits"] = json!(["Person"]);
    assert_eq!(json!(change.record.job), held);
    assert_ne!(change.record.last_progress_at, LONG_AGO);
    assert!(!change.announced);

    let (change, ()) = written_over(pending(), |record| checkpointed(&record.job, &checkpoint));
    assert_eq!(change, None);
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
        let (written, answer) = applied(&before, |record| cancelled(&record.job));
        assert_eq!(written, Some((as_cancelled(&before, more.clone()), true)));
        let answer = answer.expect("an open job is cancelled");
        assert_eq!(answer.metadata.revision, REVISION + 1);
        assert_eq!(json!(answer.cancelled_by), more["cancelledBy"]);
    }
}

/// A retry is another attempt: what was asked, begun, done and reported of
/// the last is not said of it.
#[test]
fn a_job_that_is_retried_forgets_the_attempt_that_failed() {
    let before = running(0, Some(BOB));
    let (written, answer) = applied(&before, |record| {
        failed(
            &record.job,
            "it broke",
            &Checkpoint::default(),
            Some(FailureClass::Transient),
        )
    });
    let mut retried = next(&pending().job);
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
        applied(&heard_of, |record| swept(record, STALE, "gone")),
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
        let (written, answer) = applied(&before, |record| swept(record, STALE, "gone"));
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
