//! One engine at work at a knowledge base: what it claims, and what ends its
//! work.

use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use xynolog::testing::ContentCall;
use xynolog_logging::testing::logging;
use xynolog_worker_jobs::testing::{Rig, says_nothing_of_its_making};

use crate::tests::{
    BEFORE_LONG, Model, a_little_passes, at, before_long, engine, generating, jobs_of,
    knowledge_base, marking, marks, said,
};
use crate::unserved::Unserved;

/// How long a held job may show no activity, and how long after that it can be
/// before it is found.
const STALLS_AFTER: Duration = Duration::from_secs(900);
const FOUND_WITHIN: Duration = Duration::from_secs(61);

fn ended() -> Unserved {
    Unserved::Trouble("the stream there ended: nothing more can be claimed".to_owned())
}

fn claims(rig: &Rig) -> usize {
    rig.sent("job:claim").len()
}

#[tokio::test(start_paused = true)]
async fn each_job_claimed_is_done_and_the_next_is_claimed_when_it_is_settled() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    rig.queue(marking("job-2", "highlighting"));
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        a_little_passes().await;
        assert_eq!(jobs_of(&rig, "job:complete"), ["job-1", "job-2"]);
        // One claim when it began, and one as each job was settled: the last was told nothing is pending.
        assert_eq!(claims(&rig), 3);
        stopping.cancel();
    };
    let working = async { tokio::join!(engine.work(&there, &stopping), stop) };
    assert_eq!(before_long(working).await.0, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_claim_refused_as_unauthorized_refuses_the_worker_and_no_other_is_made() {
    logging();
    let rig = knowledge_base();
    rig.refuse_claims(Some(
        json!({ "code": "unauthorized", "message": "This agent is not a worker" }),
    ));
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    assert_eq!(
        before_long(engine.work(&at(&rig), &CancellationToken::new())).await,
        Err(Unserved::Refused(
            "a claim there was refused as unauthorized: this worker's grant there is gone"
                .to_owned()
        ))
    );
    assert_eq!(claims(&rig), 1);
}

/// What supervises the knowledge base says it, once.
#[test]
fn a_claim_refused_as_unauthorized_is_not_said_in_the_log_where_it_is_made() {
    let test = "engine::a_claim_refused_as_unauthorized_refuses_the_worker_and_no_other_is_made";
    assert_eq!(said(test, "claim-declined"), [] as [Value; 0]);
}

#[tokio::test(start_paused = true)]
async fn after_any_other_refusal_the_engine_claims_again_when_it_is_woken() {
    logging();
    let rig = knowledge_base();
    rig.refuse_claims(Some(
        json!({ "code": "peer-unavailable", "message": "The queue cannot be reached" }),
    ));
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let waking = async {
        a_little_passes().await;
        assert_eq!(claims(&rig), 1);
        rig.refuse_claims(None);
        let job = marking("job-1", "highlighting");
        rig.queue(job.clone());
        rig.announce(&job);
        a_little_passes().await;
        assert_eq!(jobs_of(&rig, "job:complete"), ["job-1"]);
        stopping.cancel();
    };
    let working = async { tokio::join!(engine.work(&there, &stopping), waking) };
    assert_eq!(before_long(working).await.0, Ok(()));
}

#[test]
fn any_other_refusal_of_a_claim_is_said_in_the_log() {
    assert_eq!(
        said(
            "engine::after_any_other_refusal_the_engine_claims_again_when_it_is_woken",
            "claim-declined"
        ),
        [json!({
            "level": "warn",
            "domain": "test.local",
            "code": "bus.peer-unavailable",
            "refusal": "The queue cannot be reached",
        })]
    );
}

/// `generating`, with `change` made to what it states.
fn generating_with(id: &str, change: impl FnOnce(&mut Map<String, Value>)) -> Value {
    let mut job = generating(id);
    change(job["params"].as_object_mut().expect("params"));
    job
}

#[tokio::test(start_paused = true)]
async fn a_job_whose_params_are_not_its_type_s_fails_as_it_is_claimed_and_the_next_is_claimed() {
    let rig = knowledge_base();
    rig.queue(generating_with("no-whole-number", |params| {
        params.insert("maxTokens".to_owned(), json!(300.5));
    }));
    rig.queue(generating_with("no-title", |params| {
        params.remove("title");
    }));
    rig.queue(generating_with("no-location", |params| {
        params.insert("storageUri".to_owned(), json!(""));
    }));
    rig.queue(generating("a-generation"));
    let model = Model::finding(&[]);
    let engine = engine(&rig, &model, json!({ "jobType": "yield" }));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        a_little_passes().await;
        let failures: Vec<Value> = rig
            .sent("job:fail")
            .iter()
            .map(|failed| {
                json!([
                    failed["jobId"],
                    failed["error"],
                    failed["failureClass"],
                    failed["willRetry"]
                ])
            })
            .collect();
        let faulty = |fault: &str| {
            format!("the params of a `yield` job are not `GenerationJobParams`'s: {fault}")
        };
        assert_eq!(
            failures,
            [
                json!([
                    "no-whole-number",
                    faulty("its `maxTokens` is malformed"),
                    "deterministic",
                    false
                ]),
                json!([
                    "no-title",
                    faulty("it has no `title`"),
                    "deterministic",
                    false
                ]),
                json!([
                    "no-location",
                    faulty("its `storageUri` is malformed"),
                    "deterministic",
                    false
                ]),
            ]
        );
        // The SDK's claims fail each before the engine is handed it, and say nothing of an instrument.
        assert_eq!(
            rig.instruments("job:fail"),
            [Value::Null, Value::Null, Value::Null]
        );
        // None was begun: the model was asked for the fourth alone.
        assert_eq!(jobs_of(&rig, "job:start"), ["a-generation"]);
        assert_eq!(jobs_of(&rig, "job:complete"), ["a-generation"]);
        model.asked(1).await;
        stopping.cancel();
    };
    let working = async { tokio::join!(engine.work(&there, &stopping), stop) };
    assert_eq!(before_long(working).await.0, Ok(()));
}

/// The gateway never takes its start, and nothing more is done for it.
#[tokio::test(start_paused = true)]
async fn a_held_job_that_stalls_is_failed_and_is_trouble_that_says_which_and_how_long_it_was_silent()
 {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    let _never_taken = rig.hold("job:start");
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    let there = at(&rig);
    let stopping = CancellationToken::new();
    let mut working = std::pin::pin!(engine.work(&there, &stopping));
    assert!(
        tokio::time::timeout(STALLS_AFTER, working.as_mut())
            .await
            .is_err(),
        "it has not stalled yet"
    );
    let stalled = tokio::time::timeout(FOUND_WITHIN, working)
        .await
        .expect("a stall is found");
    let Err(Unserved::Trouble(said)) = stalled else {
        panic!("a stall is trouble: {stalled:?}")
    };
    assert!(
        said.starts_with("the job job-1 (mark), held since 20")
            && said.contains(", has shown no activity since 20")
            && said.ends_with(" ms, past 900000 ms"),
        "{said}"
    );
    assert_eq!(jobs_of(&rig, "job:fail"), ["job-1"]);
    assert_eq!(claims(&rig), 1);
}

#[tokio::test(start_paused = true)]
async fn an_engine_that_holds_nothing_is_never_stalled() {
    let rig = knowledge_base();
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let mut working = std::pin::pin!(engine.work(&there, &stopping));
    let an_hour = Duration::from_secs(3600);
    assert!(
        tokio::time::timeout(an_hour, working.as_mut())
            .await
            .is_err()
    );
    stopping.cancel();
    assert_eq!(before_long(working).await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn what_a_job_is_done_with_is_said_of_the_job_and_not_in_what_it_makes() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    let engine = engine(
        &rig,
        &Model::finding(&["the first program"]),
        marks("highlighting"),
    );
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        a_little_passes().await;
        let [(_, annotations)] = &rig.commits()[..] else {
            panic!("one batch is committed")
        };
        annotations.iter().for_each(says_nothing_of_its_making);
        let done_with = [json!([{
            "name": "a-model", "provider": "ollama", "settings": { "temperature": 0 },
        }])];
        for channel in ["job:start", "mark:commit", "job:complete"] {
            assert_eq!(rig.instruments(channel), done_with, "{channel}");
        }
        let health = serde_json::to_value(engine.health()).expect("it is written");
        assert_eq!(
            (
                &health["engine"],
                &health["jobs"],
                &health["jobsCompleted"],
                &health["activeJob"]
            ),
            (
                &json!({ "provider": "ollama", "model": "a-model" }),
                &json!([marks("highlighting")]),
                &json!(1),
                &Value::Null
            )
        );
        stopping.cancel();
    };
    let working = async { tokio::join!(engine.work(&there, &stopping), stop) };
    assert_eq!(before_long(working).await.0, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn each_generation_says_the_settings_it_was_itself_done_with() {
    let rig = knowledge_base();
    for (id, temperature, max_tokens) in [("job-1", 0.2, 300), ("job-2", 0.4, 120)] {
        rig.queue(generating_with(id, |params| {
            params.insert("temperature".to_owned(), json!(temperature));
            params.insert("maxTokens".to_owned(), json!(max_tokens));
        }));
    }
    let engine = engine(&rig, &Model::finding(&[]), json!({ "jobType": "yield" }));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        a_little_passes().await;
        stopping.cancel();
    };
    let working = async { tokio::join!(engine.work(&there, &stopping), stop) };
    assert_eq!(before_long(working).await.0, Ok(()));

    let each = [
        json!([{
            "name": "a-model", "provider": "ollama",
            "settings": { "temperature": 0.2, "maxTokens": 300 },
        }]),
        json!([{
            "name": "a-model", "provider": "ollama",
            "settings": { "temperature": 0.4, "maxTokens": 120 },
        }]),
    ];
    for channel in ["job:start", "mark:commit", "job:complete"] {
        assert_eq!(rig.instruments(channel), each, "{channel}");
    }
    let uploads: Vec<Value> = rig
        .content
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            ContentCall::PutBinary { request, .. } => Some(json!(request.instrument)),
            _ => None,
        })
        .collect();
    assert_eq!(uploads, each);
}

/// The queue holds a job for neither, one for each, and hands each engine its
/// own.
#[tokio::test(start_paused = true)]
async fn each_engine_of_one_stream_claims_with_its_own_filters() {
    let rig = knowledge_base();
    rig.queue(marking("job-linking", "linking"));
    rig.queue(marking("job-commenting", "commenting"));
    rig.queue(marking("job-highlighting", "highlighting"));
    let model = Model::finding(&[]);
    let highlighter = engine(&rig, &model, marks("highlighting"));
    let commenter = engine(&rig, &model, marks("commenting"));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        a_little_passes().await;
        let mut done = jobs_of(&rig, "job:complete");
        done.sort();
        assert_eq!(done, ["job-commenting", "job-highlighting"]);
        assert_eq!(highlighter.health().jobs_completed, 1);
        assert_eq!(commenter.health().jobs_completed, 1);
        stopping.cancel();
    };
    let working = async {
        tokio::join!(
            highlighter.work(&there, &stopping),
            commenter.work(&there, &stopping),
            stop
        )
    };
    assert_eq!(before_long(working).await, (Ok(()), Ok(()), ()));
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_ends_with_nothing_told_to_stop_is_trouble() {
    let rig = knowledge_base();
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let ending = async {
        a_little_passes().await;
        rig.client.transport().close().await;
    };
    let working = async { tokio::join!(engine.work(&there, &stopping), ending) };
    assert_eq!(before_long(working).await.0, Err(ended()));
}

/// What the job would send next, no reply could come to.
#[tokio::test(start_paused = true)]
async fn a_stream_that_ends_while_a_job_is_held_ends_its_work() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    let model = Model::silent();
    let engine = engine(&rig, &model, marks("highlighting"));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let ending = async {
        model.asked(1).await;
        rig.client.transport().close().await;
    };
    let working = async { tokio::join!(engine.work(&there, &stopping), ending) };
    let ended_within = tokio::time::timeout(BEFORE_LONG, working).await;
    assert_eq!(ended_within.expect("it ends").0, Err(ended()));
}

#[tokio::test(start_paused = true)]
async fn told_to_stop_an_engine_fails_the_job_it_holds_and_claims_no_other() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    rig.queue(marking("job-2", "highlighting"));
    let model = Model::silent();
    let engine = engine(&rig, &model, marks("highlighting"));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        model.asked(1).await;
        stopping.cancel();
    };
    let working = async { tokio::join!(engine.work(&there, &stopping), stop) };
    assert_eq!(before_long(working).await.0, Ok(()));
    a_little_passes().await;
    assert_eq!(jobs_of(&rig, "job:fail"), ["job-1"]);
    // The SDK's claims fail it, and say nothing of an instrument.
    assert_eq!(rig.instruments("job:fail"), [Value::Null]);
    assert_eq!(claims(&rig), 1);
}
