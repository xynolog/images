//! A knowledge base of the service, life after life: what it says of itself,
//! and how long it waits before it is started again.

use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use xynolog::testing::as_id;
use xynolog::timing::{MAX_RECONNECT, TransportTiming};
use xynolog_logging::testing::logging;

use crate::knowledge_base::KnowledgeBase;
use crate::tests::{
    AGENT, Model, a_little_passes, before_long, engine, knowledge_base, marks, said,
};
use crate::unserved::Unserved;

/// A knowledge base of the service, and what is told once one is confirmed.
fn of_the_service() -> (KnowledgeBase<Model>, watch::Receiver<bool>) {
    let (confirming, confirmed) = watch::channel(false);
    let domain = "test.local".to_owned();
    (KnowledgeBase::new(domain, confirming), confirmed)
}

fn health(knowledge_base: &KnowledgeBase<Model>) -> Value {
    serde_json::to_value(knowledge_base.health()).expect("it is written")
}

fn trouble() -> Result<(), Unserved> {
    Err(Unserved::Trouble("its issuer got no answer".to_owned()))
}

fn reconnect() -> Duration {
    TransportTiming::default().reconnect
}

#[tokio::test(start_paused = true)]
async fn it_says_its_did_and_its_engines_while_it_is_working_and_only_then() {
    let (served, confirmed) = of_the_service();
    let rig = knowledge_base();
    let stopping = CancellationToken::new();
    let refuse = tokio::sync::Notify::new();
    let working = served.served(reconnect(), &stopping, async || {
        served.confirmed(
            &as_id(AGENT),
            vec![engine(
                &rig,
                &Model::called("gemma2:27b"),
                marks("highlighting"),
            )],
        );
        refuse.notified().await;
        Err(Unserved::Refused("its grant is gone".to_owned()))
    });

    let starting = json!({ "domain": "test.local", "state": "starting" });
    assert_eq!(health(&served), starting);
    assert!(!*confirmed.borrow());
    let watching = async {
        a_little_passes().await;
        assert!(*confirmed.borrow());
        // Each engine says what a worker says of itself: it has been handed nothing.
        assert_eq!(
            health(&served),
            json!({
                "domain": "test.local",
                "state": "working",
                "did": AGENT,
                "engines": [{
                    "engine": { "provider": "ollama", "model": "gemma2:27b" },
                    "jobs": [marks("highlighting")],
                    "lastQueuedEventAt": null,
                    "lastClaimAt": null,
                    "lastFinishedAt": null,
                    "lastActivityAt": null,
                    "activeJob": null,
                    "jobsCompleted": 0,
                }],
            })
        );
        refuse.notify_one();
    };
    before_long(async { tokio::join!(working, watching) }).await;
    let refused = json!({ "domain": "test.local", "state": "refused" });
    assert_eq!(health(&served), refused);
}

#[tokio::test(start_paused = true)]
async fn one_that_refuses_the_worker_is_not_started_again() {
    logging();
    let (served, _confirmed) = of_the_service();
    let lives = Mutex::new(0);
    let stopping = CancellationToken::new();
    let working = served.served(reconnect(), &stopping, async || {
        *lives.lock().expect("the count") += 1;
        Err(Unserved::Refused("its grant is gone".to_owned()))
    });
    before_long(working).await;
    assert_eq!(*lives.lock().expect("the count"), 1);
}

#[test]
fn a_refusal_is_said_once_in_the_log() {
    assert_eq!(
        said(
            "knowledge_base::one_that_refuses_the_worker_is_not_started_again",
            "Knowledge base refused the worker"
        ),
        [json!({ "level": "error", "domain": "test.local", "reason": "its grant is gone" })]
    );
}

/// When each life began, from the first, where `live` is each in turn and the
/// service is told to stop as the last begins.
async fn begun(
    served: &KnowledgeBase<Model>,
    lives: usize,
    live: impl AsyncFn(usize) -> Result<(), Unserved>,
) -> Vec<Duration> {
    let stopping = CancellationToken::new();
    let first = Instant::now();
    let begun = Mutex::new(Vec::new());
    served
        .served(reconnect(), &stopping, async || {
            let nth = {
                let mut begun = begun.lock().expect("the lives");
                begun.push(first.elapsed());
                begun.len()
            };
            if nth == lives {
                stopping.cancel();
                return Ok(());
            }
            live(nth).await
        })
        .await;
    begun.into_inner().expect("the lives")
}

/// The waits between each two of `begun`, to the millisecond the timer keeps.
fn waits(begun: &[Duration]) -> Vec<u64> {
    begun
        .windows(2)
        .map(|two| u64::try_from((two[1] - two[0]).as_millis()).expect("a wait"))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn each_further_start_waits_twice_the_one_before_up_to_the_sdk_s_ceiling() {
    logging();
    let (served, _confirmed) = of_the_service();
    let begun = begun(&served, 7, async |_| trouble()).await;
    let expected = [5_000, 10_000, 20_000, 40_000, 60_000, 60_000];
    assert_eq!(waits(&begun), expected);
    assert_eq!(
        (expected[0], expected[5]),
        (
            u64::try_from(reconnect().as_millis()).expect("a wait"),
            u64::try_from(MAX_RECONNECT.as_millis()).expect("a wait")
        )
    );
}

#[test]
fn each_trouble_is_said_in_the_log_with_the_wait_after_it() {
    let waits: Vec<Value> = said(
        "knowledge_base::each_further_start_waits_twice_the_one_before_up_to_the_sdk_s_ceiling",
        "Knowledge base in trouble \u{2014} starting it again",
    );
    let expected: Vec<Value> = [5_000, 10_000, 20_000, 40_000, 60_000, 60_000]
        .iter()
        .map(|wait| {
            json!({
                "level": "warn",
                "domain": "test.local",
                "error": "its issuer got no answer",
                "waitMs": wait,
            })
        })
        .collect();
    assert_eq!(waits, expected);
}

/// The fourth life is confirmed before its trouble, as a stream that ends
/// after it was open is.
#[tokio::test(start_paused = true)]
async fn after_a_life_that_was_confirmed_the_wait_is_the_first_again() {
    let (served, _confirmed) = of_the_service();
    let begun = begun(&served, 7, async |nth| {
        if nth == 4 {
            served.confirmed(&as_id(AGENT), Vec::new());
        }
        trouble()
    })
    .await;
    assert_eq!(
        waits(&begun),
        [5_000, 10_000, 20_000, 5_000, 10_000, 20_000]
    );
}

#[tokio::test(start_paused = true)]
async fn one_that_is_told_to_stop_while_it_waits_is_not_started_again() {
    let (served, _confirmed) = of_the_service();
    let stopping = CancellationToken::new();
    let lives = Mutex::new(0);
    let working = served.served(reconnect(), &stopping, async || {
        *lives.lock().expect("the count") += 1;
        trouble()
    });
    let stop = async {
        a_little_passes().await;
        assert_eq!(health(&served)["state"], "starting");
        stopping.cancel();
    };
    let began = Instant::now();
    tokio::join!(working, stop);
    assert!(began.elapsed() < Duration::from_secs(1), "it did not wait");
    assert_eq!(*lives.lock().expect("the count"), 1);
}
