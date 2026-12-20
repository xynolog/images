//! A `yield` job stops before it uploads: once its model has answered, and
//! once a compile has ended. It never stops inside either.

use std::time::Duration;

use serde_json::json;
use tokio::time::{sleep, timeout};

use super::compiler::Compiler;
use super::made::{DoesYieldJobs, NEW, generating, job, pdf_job};
use super::writer::Writer;
use xynolog_worker_jobs::testing::{Rig, SOURCE};

const BROKEN: &str = "#let broken = [unclosed";

#[tokio::test(start_paused = true)]
async fn a_job_cancelled_by_the_time_its_model_has_answered_makes_nothing_of_the_answer_and_reports_nothing_more()
 {
    // Q3 and Q5.
    let rig = Rig::for_a_job();
    let cancel = rig.canceller();
    let writer = Writer::answering(move |_| {
        // It arrives while the generation is under way, and does not end it (Q4).
        cancel();
        ("A claim. [[res-source]]".to_owned(), "end_turn")
    });

    let made = rig.written(job(json!({ "cite": true })), &writer).await;

    made.was_cancelled();
    assert_eq!((writer.asked().len(), writer.unanswered()), (1, 0));
    assert_eq!(rig.reports(), [generating()]);
    assert!(rig.uploads().is_empty());
    assert_eq!(rig.commits(), []);
}

#[tokio::test]
async fn a_job_for_a_pdf_cancelled_while_its_model_writes_compiles_nothing_of_that_answer_be_it_the_first_or_a_repair()
 {
    for cancelled_on in [1, 2] {
        let rig = Rig::for_a_job();
        let cancel = rig.canceller();
        let writer = Writer::answering(move |nth| {
            if nth + 1 == cancelled_on {
                cancel();
            }
            (BROKEN.to_owned(), "end_turn")
        });
        let compiler = Compiler::recording();

        let made = rig.compiled(pdf_job(json!({})), &writer, &compiler).await;

        made.was_cancelled();
        assert_eq!(
            (writer.asked().len(), compiler.sources().len()),
            (cancelled_on, cancelled_on - 1)
        );
        assert_eq!(rig.reports(), [generating()]);
    }
}

#[tokio::test]
async fn a_job_cancelled_while_its_source_compiles_stops_once_the_compile_has_ended() {
    // Whatever came of the compile: no repair is asked for, no marked source is compiled, and nothing is uploaded.
    for (written, stop_reason, compiles) in [
        (BROKEN, "end_turn", 1),
        (BROKEN, "max_tokens", 1),
        ("= Title", "end_turn", 1),
        ("Tea is hot, says [[ctx-9]].", "end_turn", 1),
        ("Tea is hot, says [[ctx-9]].", "end_turn", 2),
    ] {
        let rig = Rig::for_a_job();
        let writer = Writer::stopped_for(stop_reason, written);
        let compiler = Compiler::recording();
        let (_claims, held) = rig.yielding(pdf_job(json!({ "cite": true }))).await;
        let cancelling = async {
            while compiler.sources().len() + 1 < compiles {
                sleep(Duration::from_millis(1)).await;
            }
            compiler.hold();
            while compiler.sources().len() < compiles {
                sleep(Duration::from_millis(1)).await;
            }
            rig.cancelled(held.cancelled()).await;
            compiler.let_go();
        };

        let (made, ()) = timeout(Duration::from_secs(20), async {
            tokio::join!(rig.generated(&held, &writer, &compiler), cancelling)
        })
        .await
        .expect("the job compiles its source, and the compile is let go");

        made.was_cancelled();
        assert_eq!(compiler.sources().len(), compiles, "{written}");
        assert_eq!(writer.asked().len(), 1);
        assert_eq!(rig.reports(), [generating()]);
        assert!(rig.uploads().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_job_cancelled_once_it_has_uploaded_runs_to_its_end() {
    // Q3: it is settled as it would have been. The cancellation arrives while the source's link is with the record.
    let rig = Rig::for_a_job();
    rig.cancel_as_it_commits();
    let writer = Writer::writing(&["[[ctx-9: Tea is hot]]."]);
    let made = rig.written(job(json!({ "cite": true })), &writer).await;
    assert_eq!(made.result()["resourceId"], NEW);
    let commits = rig.commits();
    let resources: Vec<&str> = commits.iter().map(|(on, _)| on.as_str()).collect();
    assert_eq!(resources, [SOURCE, NEW]);
}
