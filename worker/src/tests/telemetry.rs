//! What a held job tells OpenTelemetry, against the `job:{jobType}` row and
//! the `xynolog.job.*` rows of Protocol's
//! `specs/src/service-telemetry/telemetry.json`.

use std::collections::BTreeMap;
use std::sync::Arc;

use opentelemetry::trace::{SpanKind, Status};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use xynolog::errors::TransportError;
use xynolog::types::KbDid;
use xynolog_worker_jobs::testing::recorded::{Attributes, counted, recorded_kb, spans_of};
use xynolog_worker_jobs::testing::{JOB, Rig, SOURCE};

use crate::tests::{
    Model, a_little_passes, at, before_long, engine, generating, knowledge_base, marking, marks,
};

/// A knowledge base named `name`, whose dispatcher has `job`, and whose
/// telemetry will be read.
fn at_a_kb(name: &str, job: Value) -> Rig {
    let mut rig = knowledge_base();
    rig.kb = recorded_kb(name);
    rig.queue(job);
    rig
}

/// Have one engine at work on `jobs` until it has settled what it was handed,
/// with `meanwhile` going on beside it.
async fn worked(rig: &Rig, model: &Arc<Model>, jobs: Value, meanwhile: impl Future<Output = ()>) {
    let stopping = CancellationToken::new();
    let engine = engine(rig, model, jobs);
    let there = at(rig);
    let stop = async {
        meanwhile.await;
        a_little_passes().await;
        stopping.cancel();
    };
    let working = async { tokio::join!(engine.work(&there, &stopping), stop) };
    let (ended, ()) = before_long(working).await;
    assert_eq!(ended, Ok(()));
}

/// The same, at work on highlighting, with nothing going on beside it.
async fn highlighted(rig: &Rig, model: &Arc<Model>) {
    worked(rig, model, marks("highlighting"), async {}).await;
}

fn of(pairs: &[(&str, &str)]) -> Attributes {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn marks_that(outcome: &str) -> Vec<(Attributes, u64)> {
    let filed = of(&[
        ("job.type", "mark"),
        ("job.motivation", "highlighting"),
        ("job.outcome", outcome),
    ]);
    vec![(filed, 1)]
}

fn job_counts(kb: &KbDid) -> Vec<(Attributes, u64)> {
    let counts = counted(kb, "xynolog.job.outcome");
    assert_eq!(counts, counted(kb, "xynolog.job.duration"));
    counts
}

#[tokio::test(start_paused = true)]
async fn a_mark_job_s_span_names_it_and_its_count_how_it_ended() {
    let rig = at_a_kb("job-span", marking(JOB, "highlighting"));
    highlighted(&rig, &Model::finding(&["the first program"])).await;

    let spans = spans_of(&rig.kb);
    let [(span, attributes)] = &spans
        .into_iter()
        .filter(|(span, _)| span.name.starts_with("job:"))
        .collect::<Vec<_>>()[..]
    else {
        panic!("the job has one span")
    };
    assert_eq!(
        (&*span.name, &span.span_kind),
        ("job:mark", &SpanKind::Consumer)
    );
    assert_eq!(span.status, Status::Unset);
    assert_eq!(
        *attributes,
        of(&[
            ("xynolog.kb", rig.kb.as_str()),
            ("job.type", "mark"),
            ("job.motivation", "highlighting"),
            ("job.id", JOB),
            ("resource.id", SOURCE),
        ])
    );
    assert_eq!(job_counts(&rig.kb), marks_that("completed"));
}

#[tokio::test(start_paused = true)]
async fn a_job_s_work_and_its_settle_are_in_the_job_s_span() {
    let rig = at_a_kb("job-children", marking(JOB, "highlighting"));
    highlighted(&rig, &Model::finding(&[])).await;

    let spans: BTreeMap<String, _> = spans_of(&rig.kb)
        .into_iter()
        .map(|(span, _)| (span.name.to_string(), span))
        .collect();
    let (job, prepared) = (&spans["job:mark"], &spans["detection:prepare"]);
    assert_eq!(prepared.parent_span_id, job.span_context.span_id());
    let settled = rig
        .transport
        .emitted()
        .into_iter()
        .find(|frame| frame.bus_frame.channel == "job:complete")
        .and_then(|frame| frame.trace)
        .expect("the completion is sent in a trace");
    let of_the_job = format!(
        "00-{}-{}-01",
        job.span_context.trace_id(),
        job.span_context.span_id()
    );
    assert_eq!(settled.traceparent, of_the_job);
}

#[tokio::test(start_paused = true)]
async fn a_job_that_fails_marks_its_span_and_is_counted_as_failed() {
    let rig = at_a_kb("job-failed", marking(JOB, "highlighting"));
    rig.refuse_a_commit("The record is full");
    highlighted(&rig, &Model::finding(&["the first program"])).await;

    let spans = spans_of(&rig.kb);
    let (span, _) = spans
        .iter()
        .find(|(span, _)| span.name == "job:mark")
        .expect("the job's span");
    assert!(
        matches!(&span.status, Status::Error { description } if description.contains("The record is full")),
        "{:?}",
        span.status
    );
    assert_eq!(job_counts(&rig.kb), marks_that("failed"));
}

/// The work was done, and nobody was told so: it will be handed out again.
#[tokio::test(start_paused = true)]
async fn a_job_whose_completion_is_not_taken_is_counted_as_failed() {
    let rig = at_a_kb("job-untaken", marking(JOB, "highlighting"));
    rig.refuse(
        "job:complete",
        TransportError::of_status("/bus/emit 400: refused", 400, None),
    );
    highlighted(&rig, &Model::finding(&[])).await;
    assert_eq!(job_counts(&rig.kb), marks_that("failed"));
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_job_is_counted_as_cancelled() {
    let rig = at_a_kb("job-cancelled", marking(JOB, "highlighting"));
    let model = Model::silent();
    let cancelling = async {
        model.asked(1).await;
        rig.canceller()();
        a_little_passes().await;
        model.answer();
    };
    worked(&rig, &model, marks("highlighting"), cancelling).await;
    assert_eq!(job_counts(&rig.kb), marks_that("cancelled"));
}

#[tokio::test(start_paused = true)]
async fn a_job_held_when_the_worker_is_told_to_stop_is_counted_as_failed() {
    let rig = at_a_kb("job-stopped", marking(JOB, "highlighting"));
    let model = Model::silent();
    worked(&rig, &model, marks("highlighting"), model.asked(1)).await;
    assert_eq!(job_counts(&rig.kb), marks_that("failed"));
}

#[tokio::test(start_paused = true)]
async fn a_yield_job_states_no_motivation() {
    let rig = at_a_kb("job-yield", generating(JOB));
    let jobs = json!({ "jobType": "yield" });
    worked(&rig, &Model::finding(&[]), jobs, async {}).await;

    let spans = spans_of(&rig.kb);
    let (_, attributes) = spans
        .iter()
        .find(|(span, _)| span.name == "job:yield")
        .expect("the job's span");
    assert!(!attributes.contains_key("job.motivation"));
    let filed = of(&[("job.type", "yield"), ("job.outcome", "completed")]);
    assert_eq!(job_counts(&rig.kb), [(filed, 1)]);
}
