//! One held job, from its claim to the end of its attempt.

use std::sync::Arc;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use xynolog::claims::Worker;
use xynolog::prelude::JobNamespace;
use xynolog::service_texts::{
    worker_messages_errors_base_in_trouble, worker_messages_errors_not_served,
    worker_messages_job_mark, worker_messages_job_yield,
};
use xynolog_logging::testing::logging;
use xynolog_worker_jobs::testing::{JOB, PDF, Rig, SOURCE, source, waiting};

use crate::agent::channels;
use crate::engine::{DoesWith, There};
use crate::held_job::hold;
use crate::interruptions::Interruptions;
use crate::testing::{generations, texts};
use crate::tests::{
    Model, TEXT, a_little_passes, asking, at, before_long, ends, generating, giving_text, jobs_of,
    knowledge_base, marking, marks, reading, said, saying, sequence,
};

const PASSAGE: &str = "the first program";

/// What a job to mark a resource is said to be done with here.
fn instrument() -> Value {
    json!([{ "name": "a-model", "provider": "ollama", "settings": { "temperature": 0 } }])
}

/// Hold the job the dispatcher has with an engine that has `model`, until its
/// attempt is over.
async fn held(rig: &Rig, model: &Arc<Model>) {
    before_long(held_until(
        rig,
        &at(rig),
        &asking(model),
        &CancellationToken::new(),
    ))
    .await;
}

/// The same `there`, with an engine that does its jobs `with` that, where the
/// service is told to stop once `stopping` is cancelled. It claims jobs of
/// each kind: what it is handed is the test's to say.
async fn held_until(
    rig: &Rig,
    there: &There,
    with: &DoesWith<Model>,
    stopping: &CancellationToken,
) {
    let every_job = serde_json::from_value(json!([
        generations(),
        texts(),
        marks("highlighting"),
        marks("commenting"),
    ]))
    .expect("what is claimed");
    let worker = Worker::new(every_job, None, None);
    let claims = rig.client.job.claim(&worker, None);
    let mut interruptions = Interruptions::of(there, &claims, stopping);
    let handed = before_long(claims.next()).await;
    let Some(Ok(job)) = handed else {
        panic!("no job was handed over")
    };
    hold(there, with, job, &mut interruptions).await;
}

/// A knowledge base whose dispatcher has one job, to highlight its resource.
fn with_a_job() -> Rig {
    let rig = knowledge_base();
    rig.queue(marking(JOB, "highlighting"));
    rig
}

/// One whose job is to highlight a text that is asked about in more than one
/// piece, with a passage in the first and in the last.
fn with_a_long_job() -> Rig {
    let rig = with_a_job();
    let between = "Nothing here is worth a mark. ".repeat(400);
    let text = format!("{TEXT}\n\n{between}\n\nShe did not write the last program.");
    rig.text("text/markdown", &text);
    rig
}

/// The one end of the job's attempt.
fn the_end(rig: &Rig) -> Value {
    let said = rig.sent("job:settle");
    let [end] = &said[..] else {
        panic!("its attempt ends once: {said:?}")
    };
    end.clone()
}

fn not_known() -> Value {
    json!({ "code": "not-found", "message": "Job not found" })
}

// ── a job that is done ──────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_mark_job_is_read_committed_checkpointed_and_completed_in_that_order() {
    let rig = with_a_job();
    held(&rig, &Model::finding(&[PASSAGE])).await;

    assert_eq!(
        sequence(&rig)[..6],
        [
            "job:register-workers",
            "job:claim",
            "browse:resource-requested",
            "mark:commit",
            "job:checkpoint",
            "job:settle",
        ]
    );
    assert_eq!(
        the_end(&rig),
        json!({
            "jobId": JOB,
            "attempt": 1,
            "outcome": "completed",
            "result": { "found": 1 },
            "instrument": instrument(),
        })
    );
    assert_eq!(rig.instruments("mark:commit"), [instrument()]);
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
async fn a_yield_job_completes_with_what_it_says_of_the_resource_it_made() {
    let rig = knowledge_base();
    rig.queue(generating(JOB));
    held(&rig, &Model::finding(&[])).await;

    assert_eq!(
        sequence(&rig)[..3],
        ["job:register-workers", "job:claim", "job:settle"]
    );
    let end = the_end(&rig);
    assert_eq!(end["outcome"], "completed");
    assert_eq!(
        end["result"],
        json!({ "truncated": false, "citations": 0, "citationsDropped": 0 })
    );
    // It says the settings it was made with, which are the job's own.
    let settings = &end["instrument"][0]["settings"];
    assert!(settings["maxTokens"].is_number(), "{settings}");
}

// ── an end that is not taken ────────────────────────────────────────────

/// There is nothing more to say of it, and the engine goes on.
#[tokio::test(start_paused = true)]
async fn a_completion_the_dispatcher_refuses_is_not_followed_by_a_failure() {
    logging();
    let rig = with_a_job();
    rig.refuse_ends(not_known());
    held(&rig, &Model::finding(&[PASSAGE])).await;
    assert_eq!(the_end(&rig)["outcome"], "completed");
}

#[test]
fn a_completion_the_dispatcher_refuses_is_said_in_the_log_as_a_failure_and_as_unsent() {
    let test = "held_job::a_completion_the_dispatcher_refuses_is_not_followed_by_a_failure";
    assert_eq!(
        saying(test, "Processing job"),
        [json!({ "level": "info", "jobId": JOB, "type": "mark", "resourceId": SOURCE })]
    );
    assert_eq!(
        said(test, "job-failed"),
        [json!({
            "level": "error", "jobId": JOB, "error": "Job not found", "failureClass": null,
        })]
    );
    assert_eq!(
        said(test, "failure-unsent"),
        [json!({ "level": "error", "jobId": JOB, "error": "Job not found" })]
    );
}

/// The dispatcher answers, and says how the job stands.
#[tokio::test(start_paused = true)]
async fn logging_a_completion_that_comes_after_the_attempt_was_over() {
    logging();
    let rig = with_a_job();
    let (there, model) = (at(&rig), Model::silent());
    let (with, never) = (asking(&model), CancellationToken::new());
    let ending = async {
        model.asked(1).await;
        rig.over_at_the_queue();
        model.answer();
    };
    before_long(async { tokio::join!(held_until(&rig, &there, &with, &never), ending) }).await;
    assert_eq!(the_end(&rig)["outcome"], "completed");
}

#[test]
fn an_end_that_comes_after_the_attempt_was_over_is_logged_with_how_the_job_stands() {
    let test = "held_job::logging_a_completion_that_comes_after_the_attempt_was_over";
    let why = "the attempt was over before: the job is cancelled by now";
    assert_eq!(
        said(test, "job-failed"),
        [json!({
            "level": "error", "jobId": JOB, "error": why, "failureClass": "transient",
        })]
    );
    assert_eq!(
        said(test, "failure-unsent"),
        [json!({ "level": "error", "jobId": JOB, "error": why })]
    );
}

#[tokio::test(start_paused = true)]
async fn a_failure_the_dispatcher_refuses_ends_nothing_else() {
    logging();
    // The record does not have the resource: the job fails once it is read.
    let rig = Rig::naming(&channels());
    rig.queue(marking(JOB, "highlighting"));
    rig.refuse_ends(not_known());
    held(&rig, &Model::finding(&[PASSAGE])).await;
    assert_eq!(the_end(&rig)["outcome"], "failed");
}

#[test]
fn a_failure_the_dispatcher_refuses_is_said_in_the_log_after_the_job_s() {
    let test = "held_job::a_failure_the_dispatcher_refuses_ends_nothing_else";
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
        [json!({ "level": "error", "jobId": JOB, "error": "Job not found" })]
    );
}

// ── a job that fails ────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_failure_is_said_with_its_class() {
    logging();
    let rig = knowledge_base();
    rig.describe(&[json!({ "rel": "display", "mediaType": "image/png", "checksum": "ab12" })]);
    rig.queue(marking(JOB, "commenting"));
    held(&rig, &Model::finding(&[])).await;

    let mut failure = the_end(&rig);
    let error = failure["error"].take();
    assert!(error.as_str().is_some_and(|error| !error.is_empty()));
    assert_eq!(
        failure,
        json!({
            "jobId": JOB,
            "attempt": 1,
            "outcome": "failed",
            "error": null,
            "failureClass": "deterministic",
            "instrument": instrument(),
        })
    );
}

#[test]
fn a_failure_s_class_is_in_the_log() {
    let test = "held_job::a_failure_is_said_with_its_class";
    let lines = said(test, "job-failed");
    let [failed] = &lines[..] else {
        panic!("it is said once: {lines:?}")
    };
    assert_eq!(failed["failureClass"], "deterministic");
    assert_eq!(said(test, "failure-unsent"), [] as [Value; 0]);
}

/// Two pieces are read, with a passage in each, and the record refuses the
/// second's batch: the failure says how far the first got.
#[tokio::test(start_paused = true)]
async fn a_failure_says_where_this_attempt_left_the_job() {
    let rig = with_a_long_job();
    rig.refuse_a_commit_after(1, "The record is full");
    let model = Model::finding_in_turn(&[&[PASSAGE], &["the last program"]]);
    held(&rig, &model).await;

    let checkpoints = rig.sent("job:checkpoint");
    let [reached] = &checkpoints[..] else {
        panic!("one piece is done: {checkpoints:?}")
    };
    let failure = the_end(&rig);
    assert_eq!(failure["error"], "The record is full");
    assert!(reached["unitCursors"]["highlighting"].is_object());
    assert_eq!(failure["unitCursors"], reached["unitCursors"]);
}

/// The dispatcher hands out what its worker takes, so the two disagree about
/// the job.
#[tokio::test(start_paused = true)]
async fn a_job_its_worker_does_not_take_fails_for_good_unread() {
    let rig = knowledge_base();
    rig.queue_for_whoever_claims(marking(JOB, "assessing"));
    held(&rig, &Model::finding(&[])).await;
    fails_unread(&rig, &worker_messages_job_mark("assessing"));
    assert_eq!(rig.instruments("job:settle"), [instrument()]);
}

/// Each is claimed for all the same: the engine has no way to do it (G4, W8).
#[tokio::test(start_paused = true)]
async fn a_job_the_engine_has_nothing_to_do_it_with_fails_for_good_unread() {
    let asked = Model::finding(&[]);
    for (job, with, called) in [
        (
            giving_text(JOB),
            asking(&asked),
            worker_messages_job_yield("anchored-text"),
        ),
        (
            generating(JOB),
            reading(),
            worker_messages_job_yield("resource"),
        ),
        (
            marking(JOB, "highlighting"),
            reading(),
            worker_messages_job_mark("highlighting"),
        ),
    ] {
        let rig = knowledge_base();
        rig.queue_for_whoever_claims(job);
        let (there, never) = (at(&rig), CancellationToken::new());
        before_long(held_until(&rig, &there, &with, &never)).await;
        fails_unread(&rig, &called);
        assert!(rig.instruments("job:settle")[0].is_array());
    }
}

/// Holds that the job, which its messages call `called`, failed for good with
/// nothing read of it.
fn fails_unread(rig: &Rig, called: &str) {
    assert_eq!(
        sequence(rig)[..3],
        ["job:register-workers", "job:claim", "job:settle"]
    );
    let failure = the_end(rig);
    assert_eq!(failure["outcome"], "failed");
    assert_eq!(failure["error"], worker_messages_errors_not_served(called));
    assert_eq!(failure["failureClass"], "deterministic");
}

// ── what interrupts it ──────────────────────────────────────────────────

/// It is the claims' own end, which says nothing of what the job was done with
/// or of how far it got.
#[tokio::test(start_paused = true)]
async fn a_job_held_when_the_service_is_told_to_stop_is_given_back_and_nothing_more_is_said_of_it()
{
    logging();
    let rig = with_a_job();
    let (there, model, stopping) = (at(&rig), Model::silent(), CancellationToken::new());
    let with = asking(&model);
    let stop = async {
        model.asked(1).await;
        stopping.cancel();
    };
    before_long(async { tokio::join!(held_until(&rig, &there, &with, &stopping), stop) }).await;
    assert_eq!(
        the_end(&rig),
        json!({ "jobId": JOB, "attempt": 1, "outcome": "released" })
    );
    a_little_passes().await;
    let told = rig.transport.emitted().len();
    model.answer();
    a_little_passes().await;
    assert_eq!(rig.transport.emitted().len(), told);
}

#[test]
fn a_job_that_is_given_back_did_not_fail() {
    let test = "held_job::a_job_held_when_the_service_is_told_to_stop_is_given_back_and_nothing_more_is_said_of_it";
    assert_eq!(saying(test, "Processing job").len(), 1);
    assert_eq!(said(test, "job-failed"), [] as [Value; 0]);
}

/// What it made may be the record's by then (P2).
#[tokio::test(start_paused = true)]
async fn a_job_that_has_sent_its_upload_when_the_service_is_told_to_stop_waits_for_the_answer_and_is_done()
 {
    let rig = knowledge_base();
    rig.queue(generating(JOB));
    let answer = rig.hold_uploads();
    let (there, model, stopping) = (at(&rig), Model::finding(&[]), CancellationToken::new());
    let with = asking(&model);
    let stop = async {
        a_little_passes().await;
        stopping.cancel();
        a_little_passes().await;
        // That it takes no more is said while the upload is still unanswered.
        let lists = rig.sent("job:register-workers");
        assert_eq!(lists.len(), 2, "{lists:?}");
        assert_eq!(lists[1]["workers"][0].get("id"), None);
        assert_eq!(rig.sent("job:settle"), [] as [Value; 0]);
        answer.send_replace(true);
    };
    before_long(async { tokio::join!(held_until(&rig, &there, &with, &stopping), stop) }).await;
    assert_eq!(the_end(&rig)["outcome"], "completed");
}

#[tokio::test(start_paused = true)]
async fn trouble_at_the_knowledge_base_fails_the_job_as_one_that_may_be_tried_again() {
    let rig = with_a_job();
    let (there, model, never) = (at(&rig), Model::silent(), CancellationToken::new());
    let with = asking(&model);
    let failing = async {
        model.asked(1).await;
        there.meets_trouble("another job there has stalled");
    };
    before_long(async { tokio::join!(held_until(&rig, &there, &with, &never), failing) }).await;
    assert_eq!(
        the_end(&rig),
        json!({
            "jobId": JOB,
            "attempt": 1,
            "outcome": "failed",
            "error": worker_messages_errors_base_in_trouble("another job there has stalled"),
            "failureClass": "transient",
            "instrument": instrument(),
        })
    );
}

/// Given up, an end under way leaves a job whose work is done to be handed out
/// again.
#[tokio::test(start_paused = true)]
async fn an_end_under_way_is_said_whatever_would_interrupt_the_work() {
    for told_to_stop in [true, false] {
        let rig = with_a_job();
        let take = rig.hold("job:settle");
        let (there, stopping) = (at(&rig), CancellationToken::new());
        let with = asking(&Model::finding(&[PASSAGE]));
        let interrupting = async {
            a_little_passes().await;
            assert_eq!(jobs_of(&rig, "job:checkpoint"), [JOB]);
            assert_eq!(rig.sent("job:settle"), [] as [Value; 0]);
            if told_to_stop {
                stopping.cancel();
            } else {
                there.meets_trouble("another job there has stalled");
            }
            a_little_passes().await;
            take.send_replace(true);
        };
        let working = held_until(&rig, &there, &with, &stopping);
        before_long(async { tokio::join!(working, interrupting) }).await;
        assert_eq!(the_end(&rig)["outcome"], "completed");
    }
}

// ── a job that is let go of ─────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_job_somebody_asks_to_stop_goes_on_to_its_next_stopping_place_and_is_let_go_of() {
    logging();
    let rig = with_a_long_job();
    let model = Model::silent();
    let asking_to_stop = async {
        model.asked(1).await;
        rig.stopper()();
        a_little_passes().await;
        // Nothing is ended: the model is still asked.
        assert_eq!(rig.sent("job:settle"), [] as [Value; 0]);
        model.answer();
    };
    before_long(async { tokio::join!(held(&rig, &model), asking_to_stop) }).await;
    // It was partway through its one unit, so no unit is named.
    assert_eq!(
        the_end(&rig),
        json!({
            "jobId": JOB, "attempt": 1, "outcome": "released", "instrument": instrument(),
        })
    );
    assert_eq!(jobs_of(&rig, "job:checkpoint"), [JOB]);
}

#[test]
fn that_somebody_asked_for_the_held_job_to_stop_is_said_in_the_log() {
    let test =
        "held_job::a_job_somebody_asks_to_stop_goes_on_to_its_next_stopping_place_and_is_let_go_of";
    assert_eq!(
        said(test, "cancel-requested"),
        [json!({ "level": "info", "jobId": JOB })]
    );
    assert_eq!(said(test, "job-failed"), [] as [Value; 0]);
}

/// The dispatcher gives it out again once the text is there (N4).
#[tokio::test(start_paused = true)]
async fn a_job_whose_resource_is_to_be_given_its_text_is_let_go_of_with_what_it_would_be_done_with()
{
    let rig = Rig::naming(&channels());
    rig.hold_file(&source(), "application/pdf", PDF);
    rig.queue(marking(JOB, "highlighting"));
    rig.queue_lists(vec![vec![waiting(&giving_text("job-text"))]]);
    held(&rig, &Model::finding(&[])).await;
    assert_eq!(ends(&rig, "released").len(), 1);
    assert_eq!(
        the_end(&rig),
        json!({
            "jobId": JOB, "attempt": 1, "outcome": "released", "instrument": instrument(),
        })
    );
}
