//! One held job, from its claim to its settle.

use std::future::pending;
use std::ops::ControlFlow;
use std::pin::pin;

use serde_json::{Value, json};
use tokio::sync::watch;
use xynolog::errors::{TransportError, TransportErrorCode};
use xynolog::prelude::JobNamespace;
use xynolog::service_texts::{worker_messages_errors_not_served, worker_messages_job_mark};
use xynolog::types::ClaimOptions;
use xynolog_logging::testing::logging;
use xynolog_worker_jobs::testing::{JOB, Rig, SOURCE, instrument};
use xynolog_worker_jobs::work::AtWork;

use crate::agent::channels;
use crate::held_job::hold;
use crate::tests::{
    Model, TEXT, a_little_passes, before_long, generating, jobs_of, knowledge_base, marking, marks,
    no_compiler, said, saying, sequence,
};

const PASSAGE: &str = "the first program";

/// Hold the job the dispatcher has, until it is settled or `interrupted`
/// answers.
async fn held<Why>(
    rig: &Rig,
    model: &Model,
    interrupted: impl Future<Output = Why>,
) -> ControlFlow<Why> {
    let every_job = serde_json::from_value(json!([
        { "jobType": "yield" },
        marks("highlighting"),
        marks("commenting"),
    ]))
    .expect("what is claimed");
    let claims = rig.client.job.claim(ClaimOptions::new(every_job));
    let handed = before_long(claims.next()).await;
    let Some(Ok(job)) = handed else {
        panic!("no job was handed over")
    };
    let instrument = instrument();
    let at = AtWork {
        client: &rig.client,
        kb: &rig.kb,
        model,
        instrument: &instrument,
    };
    hold(&at, &no_compiler(), &claims, job, pin!(interrupted)).await
}

/// The same, where nothing interrupts it.
async fn held_to_its_end(rig: &Rig, model: &Model) {
    let left = before_long(held(rig, model, pending::<()>())).await;
    assert_eq!(left, ControlFlow::Continue(()));
}

/// A knowledge base whose dispatcher has one job, to highlight its resource.
fn with_a_job() -> Rig {
    let rig = knowledge_base();
    rig.queue(marking(JOB, "highlighting"));
    rig
}

/// Holds that the one message of the job sent on each of `channels` says what
/// it was done with.
fn says_what_it_was_done_with(rig: &Rig, channels: &[&str]) {
    for channel in channels {
        assert_eq!(rig.instruments(channel), [json!(instrument())], "{channel}");
    }
}

fn refused(status: u16, said: &str) -> TransportError {
    TransportError::of_status(said, status, None)
}

#[tokio::test(start_paused = true)]
async fn a_mark_job_is_started_read_committed_checkpointed_and_completed_in_that_order() {
    let rig = with_a_job();
    held_to_its_end(&rig, &Model::finding(&[PASSAGE])).await;

    assert_eq!(
        sequence(&rig),
        [
            "job:claim",
            "job:start",
            "browse:resource-requested",
            "mark:commit",
            "job:checkpoint",
            "job:complete",
        ]
    );
    assert_eq!(
        rig.sent("job:complete"),
        [json!({
            "resourceId": SOURCE,
            "jobId": JOB,
            "jobType": "mark",
            "attempt": 1,
            "result": { "found": 1, "persisted": 1 },
            "instrument": instrument(),
            "durability": "acknowledged",
        })]
    );
    says_what_it_was_done_with(&rig, &["job:start", "mark:commit"]);
    // Where the job stands says nothing of what it is done with.
    for channel in ["job:checkpoint", "job:report-progress"] {
        let said = rig.instruments(channel);
        assert!(!said.is_empty(), "{channel}");
        assert!(said.iter().all(Value::is_null), "{channel}: {said:?}");
    }
    let [(resource, annotations)] = &rig.commits()[..] else {
        panic!("one batch is committed")
    };
    assert_eq!((resource.as_str(), annotations.len()), (SOURCE, 1));
}

#[tokio::test(start_paused = true)]
async fn a_yield_job_is_started_and_completes_with_the_resource_it_made() {
    let rig = knowledge_base();
    rig.queue(generating(JOB));
    held_to_its_end(&rig, &Model::finding(&[])).await;

    assert_eq!(
        sequence(&rig),
        ["job:claim", "job:start", "mark:commit", "job:complete"]
    );
    let completions = rig.sent("job:complete");
    let [completion] = &completions[..] else {
        panic!("it completes once")
    };
    assert_eq!(completion["jobType"], "yield");
    assert_eq!(completion["result"]["resourceName"], "Generated");
    says_what_it_was_done_with(&rig, &["job:start", "mark:commit", "job:complete"]);
}

/// What the gateway refuses is the settle: the job is released all the same,
/// and there is nothing more to say of it.
#[tokio::test(start_paused = true)]
async fn a_completion_the_gateway_does_not_take_is_not_followed_by_a_failure() {
    logging();
    let rig = with_a_job();
    rig.refuse("job:complete", refused(400, "/bus/emit 400: refused"));
    held_to_its_end(&rig, &Model::finding(&[PASSAGE])).await;
    assert_eq!(rig.sent("job:fail"), [] as [Value; 0]);
}

#[test]
fn a_completion_the_gateway_does_not_take_is_said_in_the_log() {
    let test = "held_job::a_completion_the_gateway_does_not_take_is_not_followed_by_a_failure";
    assert_eq!(
        saying(test, "Processing job"),
        [json!({ "level": "info", "jobId": JOB, "type": "mark", "resourceId": SOURCE })]
    );
    assert_eq!(
        said(test, "job-failed"),
        [json!({
            "level": "error", "jobId": JOB, "error": "/bus/emit 400: refused", "failureClass": "deterministic",
        })]
    );
    assert_eq!(said(test, "failure-unsent"), [] as [Value; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_failure_the_gateway_does_not_take_ends_nothing() {
    logging();
    // The record does not have the resource: the job fails once it is started.
    let rig = Rig::naming(&channels());
    rig.queue(marking(JOB, "highlighting"));
    rig.refuse(
        "job:fail",
        TransportError::without_response("/bus/emit got no answer", TransportErrorCode::Error),
    );
    held_to_its_end(&rig, &Model::finding(&[PASSAGE])).await;
    assert_eq!(
        sequence(&rig),
        ["job:claim", "job:start", "browse:resource-requested"]
    );
}

#[test]
fn a_failure_the_gateway_does_not_take_is_said_in_the_log_after_the_job_s() {
    let test = "held_job::a_failure_the_gateway_does_not_take_ends_nothing";
    assert_eq!(
        said(test, "job-failed"),
        [json!({
            "level": "error",
            "jobId": JOB,
            "error": format!("Resource not found: {SOURCE}"),
            "failureClass": null,
        })]
    );
    assert_eq!(
        said(test, "failure-unsent"),
        [json!({ "level": "error", "jobId": JOB, "error": "/bus/emit got no answer" })]
    );
}

#[tokio::test(start_paused = true)]
async fn a_failure_is_said_with_its_class() {
    logging();
    let rig = knowledge_base();
    rig.describe(&[json!({ "rel": "display", "mediaType": "image/png" })]);
    rig.queue(marking(JOB, "commenting"));
    held_to_its_end(&rig, &Model::finding(&[])).await;

    let mut failures = rig.sent("job:fail");
    let [failure] = &mut failures[..] else {
        panic!("it fails once")
    };
    let error = failure["error"].take();
    assert!(error.as_str().is_some_and(|error| !error.is_empty()));
    assert_eq!(
        *failure,
        json!({
            "resourceId": SOURCE,
            "jobId": JOB,
            "jobType": "mark",
            "attempt": 1,
            "error": null,
            "failureClass": "deterministic",
            "willRetry": false,
            "instrument": instrument(),
        })
    );
}

#[test]
fn a_failure_s_class_is_in_the_log() {
    let lines = said("held_job::a_failure_is_said_with_its_class", "job-failed");
    let [failed] = &lines[..] else {
        panic!("it is said once: {lines:?}")
    };
    assert_eq!(failed["failureClass"], "deterministic");
}

/// Two pieces are read, with a passage in each, and the record refuses the
/// second's batch: the failure says how far the first got.
#[tokio::test(start_paused = true)]
async fn a_failure_says_where_this_attempt_left_the_job() {
    let rig = knowledge_base();
    let between = "Nothing here is worth a mark. ".repeat(400);
    let text = format!("{TEXT}\n\n{between}\n\nShe did not write the last program.");
    rig.text("text/markdown", &text);
    rig.queue(marking(JOB, "highlighting"));
    rig.refuse_a_commit_after(1, "The record is full");
    let model = Model::finding_in_turn(&[&[PASSAGE], &["the last program"]]);
    held_to_its_end(&rig, &model).await;

    let checkpoints = rig.sent("job:checkpoint");
    let [reached] = &checkpoints[..] else {
        panic!("one piece is done: {checkpoints:?}")
    };
    let failures = rig.sent("job:fail");
    let [failure] = &failures[..] else {
        panic!("it fails once: {failures:?}")
    };
    assert_eq!(failure["error"], "The record is full");
    assert!(reached["unitCursors"]["highlighting"].is_object());
    assert_eq!(failure["unitCursors"], reached["unitCursors"]);
}

/// The dispatcher hands out what the claim accepts, so the two disagree about
/// the job.
#[tokio::test(start_paused = true)]
async fn a_job_its_claim_does_not_accept_is_started_and_fails_for_good_unread() {
    let rig = knowledge_base();
    rig.queue_for_whoever_claims(marking(JOB, "assessing"));
    held_to_its_end(&rig, &Model::finding(&[])).await;

    assert_eq!(sequence(&rig), ["job:claim", "job:start", "job:fail"]);
    says_what_it_was_done_with(&rig, &["job:start", "job:fail"]);
    let failures = rig.sent("job:fail");
    let [failure] = &failures[..] else {
        panic!("it fails once")
    };
    assert_eq!(
        (
            &failure["error"],
            &failure["failureClass"],
            &failure["willRetry"]
        ),
        (
            &json!(worker_messages_errors_not_served(
                &worker_messages_job_mark("assessing")
            )),
            &json!("deterministic"),
            &json!(false)
        )
    );
}

#[tokio::test(start_paused = true)]
async fn what_interrupts_a_job_s_work_fails_the_job_and_nothing_more_is_said_of_it() {
    let rig = with_a_job();
    let model = Model::silent();
    let (stop, mut stopped) = watch::channel(false);
    let interrupted = async {
        stopped.wait_for(|told| *told).await.expect("the test's");
        "told to stop"
    };
    let stopping = async {
        model.asked(1).await;
        stop.send_replace(true);
    };
    let (left, ()) =
        before_long(async { tokio::join!(held(&rig, &model, interrupted), stopping) }).await;
    assert_eq!(left, ControlFlow::Break("told to stop"));
    assert_eq!(
        rig.sent("job:fail"),
        [json!({
            "resourceId": SOURCE,
            "jobId": JOB,
            "jobType": "mark",
            "attempt": 1,
            "error": "The worker stopped while it held the job",
            "willRetry": true,
        })]
    );
    let told = rig.transport.emitted().len();
    model.answer();
    a_little_passes().await;
    assert_eq!(rig.transport.emitted().len(), told);
}

/// Given up, a settle under way leaves a job whose work is done to be handed
/// out again.
#[tokio::test(start_paused = true)]
async fn a_settle_under_way_is_finished_whatever_would_interrupt_the_work() {
    let rig = with_a_job();
    let completion = rig.hold("job:complete");
    let (stop, mut stopped) = watch::channel(false);
    let interrupted = async {
        stopped.wait_for(|told| *told).await.expect("the test's");
    };
    let stopping = async {
        a_little_passes().await;
        assert_eq!(jobs_of(&rig, "job:checkpoint"), [JOB]);
        assert_eq!(rig.sent("job:complete"), [] as [Value; 0]);
        stop.send_replace(true);
        a_little_passes().await;
        completion.send_replace(true);
    };
    let model = Model::finding(&[PASSAGE]);
    let (left, ()) =
        before_long(async { tokio::join!(held(&rig, &model, interrupted), stopping) }).await;
    assert_eq!(left, ControlFlow::Continue(()));
    assert_eq!(jobs_of(&rig, "job:complete"), [JOB]);
    assert_eq!(rig.sent("job:fail"), [] as [Value; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_job_goes_on_to_its_next_stopping_place_and_is_settled_as_cancelled() {
    logging();
    let rig = with_a_job();
    let model = Model::silent();
    let cancelling = async {
        model.asked(1).await;
        // Another job's cancellation is not this one's.
        rig.deliver(
            "job:cancel-requested",
            json!({ "jobId": "job-other" }),
            None,
        );
        a_little_passes().await;
        rig.canceller()();
        a_little_passes().await;
        // Nothing is ended: the model is still asked.
        assert_eq!(rig.sent("job:cancel"), [] as [Value; 0]);
        model.answer();
    };
    before_long(async { tokio::join!(held_to_its_end(&rig, &model), cancelling) }).await;
    assert_eq!(
        rig.sent("job:cancel"),
        [json!({
            "resourceId": SOURCE,
            "jobId": JOB,
            "jobType": "mark",
            "completedUnits": ["highlighting"],
        })]
    );
    assert_eq!(rig.sent("job:complete"), [] as [Value; 0]);
}

#[test]
fn a_cancellation_of_the_held_job_is_said_in_the_log_and_one_of_another_is_not() {
    assert_eq!(
        said(
            "held_job::a_cancelled_job_goes_on_to_its_next_stopping_place_and_is_settled_as_cancelled",
            "cancel-requested"
        ),
        [json!({ "level": "info", "jobId": JOB })]
    );
}

/// A cancellation that arrives before any unit is finished names none.
#[tokio::test(start_paused = true)]
async fn a_job_cancelled_before_it_finishes_a_unit_names_none() {
    let rig = with_a_job();
    let start = rig.hold("job:start");
    let model = Model::finding(&[PASSAGE]);
    let cancelling = async {
        a_little_passes().await;
        rig.canceller()();
        a_little_passes().await;
        start.send_replace(true);
    };
    before_long(async { tokio::join!(held_to_its_end(&rig, &model), cancelling) }).await;
    assert_eq!(
        rig.sent("job:cancel"),
        [json!({ "resourceId": SOURCE, "jobId": JOB, "jobType": "mark" })]
    );
}
