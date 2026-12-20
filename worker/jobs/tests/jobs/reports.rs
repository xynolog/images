//! A job's reports: its work waits for none of them to be taken, and none is
//! lost to the settling that follows.

use std::time::Duration;

use serde_json::json;
use tokio::time::sleep;
use xynolog::errors::TransportError;

use crate::mark::model::Model;
use crate::mark::ran::DoesMarkJobs;
use xynolog_worker_jobs::testing::Rig;

const REPORTS: &str = "job:report-progress";

/// Longer than a job here takes, whatever the gateway does.
const A_WHILE: Duration = Duration::from_secs(1);

#[tokio::test(start_paused = true)]
async fn a_job_goes_on_without_waiting_for_a_report_to_be_taken_and_does_not_end_until_every_one_is()
 {
    let rig = Rig::of("the first program, and what came of it");
    let take = rig.hold(REPORTS);
    let model = Model::saying(vec![vec![json!({ "exact": "the first program" })]]);
    let running = rig.ran(json!({ "motivation": "highlighting" }), &model);
    tokio::pin!(running);

    tokio::select! {
        _ = &mut running => panic!("the job ended with its reports not taken"),
        () = sleep(A_WHILE) => {}
    }
    // Its piece is committed, and where that leaves it is stated, all with no report taken.
    assert_eq!(rig.commits().len(), 1);
    assert_eq!(rig.checkpoints().len(), 1);
    assert!(rig.reports().is_empty());

    take.send_replace(true);
    assert_eq!(
        running.await.result(),
        json!({ "found": 1, "persisted": 1 })
    );
    assert_eq!(
        rig.codes(),
        [
            "loading",
            "analyzing",
            "creating-annotations",
            "complete-created"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_report_the_gateway_does_not_take_fails_nothing() {
    let rig = Rig::of("the first program, and what came of it");
    rig.refuse(
        REPORTS,
        TransportError::of_status("/bus/emit 503: not now", 503, None),
    );
    let model = Model::saying(vec![vec![json!({ "exact": "the first program" })]]);
    let ran = rig
        .ran(json!({ "motivation": "highlighting" }), &model)
        .await;
    assert_eq!(ran.result(), json!({ "found": 1, "persisted": 1 }));
    assert_eq!(rig.commits().len(), 1);
    assert!(rig.reports().is_empty());
}
