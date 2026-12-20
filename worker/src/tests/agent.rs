//! One life of the agent at a knowledge base: what its stream names, what it
//! says and answers there, and what ends its work.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use xynolog::errors::TransportError;
use xynolog_http_transport::agent::AgentSignInError;
use xynolog_http_transport::service_account::SignInError;
use xynolog_worker_jobs::testing::Rig;

use crate::agent::{channels, unsigned, work};
use crate::engine::EngineAtWork;
use crate::tests::{
    Model, a_little_passes, at, before_long, engine, jobs_of, knowledge_base, marking, marks,
    sequence,
};
use crate::unserved::Unserved;

const CALLED: &str = "xynolog-worker-of-test-local";

/// Two engines of the agent, one for highlighting and one for commenting.
fn two_engines(rig: &Rig, models: [&Arc<Model>; 2]) -> Vec<Arc<EngineAtWork<Model>>> {
    let [highlighter, commenter] = models;
    vec![
        engine(rig, highlighter, marks("highlighting")),
        engine(rig, commenter, marks("commenting")),
    ]
}

/// The reply channels of every operation a client can ask reach every stream
/// that names them: a worker names its own.
#[test]
fn the_agent_s_stream_names_the_replies_it_awaits_the_two_broadcasts_it_reads_and_the_request_it_answers()
 {
    let named = channels();
    let each_once: BTreeSet<&str> = named.iter().copied().collect();
    assert_eq!(each_once.len(), named.len(), "{named:?}");
    assert_eq!(
        each_once,
        BTreeSet::from([
            "browse:annotation-failed",
            "browse:annotation-result",
            "browse:resource-failed",
            "browse:resource-result",
            "job:cancel-requested",
            "job:claim-failed",
            "job:claimed",
            "job:limits-requested",
            "job:queued",
            "mark:commit-failed",
            "mark:commit-ok",
        ])
    );
}

#[tokio::test(start_paused = true)]
async fn the_agent_says_what_it_is_called_before_any_engine_claims() {
    let rig = knowledge_base();
    let model = Model::finding(&[]);
    let engines = two_engines(&rig, [&model, &model]);
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let taken = rig.hold("principal:profile");
    let stop = async {
        a_little_passes().await;
        assert_eq!(sequence(&rig), [] as [&str; 0]);
        taken.send_replace(true);
        a_little_passes().await;
        assert_eq!(
            sequence(&rig),
            ["principal:profile", "job:claim", "job:claim"]
        );
        assert_eq!(rig.sent("principal:profile"), [json!({ "name": CALLED })]);
        stopping.cancel();
    };
    let working = async { tokio::join!(work(&there, CALLED, &engines, &stopping), stop) };
    assert_eq!(before_long(working).await.0, Ok(()));
}

/// A client may ask as soon as the agent is confirmed.
#[tokio::test(start_paused = true)]
async fn the_engines_limits_are_answered_from_before_the_agent_says_what_it_is_called() {
    let rig = knowledge_base();
    let models = [Model::called("model-1"), Model::called("model-2")];
    let engines = two_engines(&rig, [&models[0], &models[1]]);
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let _never_taken = rig.hold("principal:profile");
    let asking = async {
        tokio::task::yield_now().await;
        rig.deliver("job:limits-requested", json!({}), Some("asked-1"));
        a_little_passes().await;
        let answers: Vec<_> = rig
            .transport
            .emitted()
            .into_iter()
            .map(|frame| frame.bus_frame)
            .collect();
        let [answer] = &answers[..] else {
            panic!("one answer is sent: {answers:?}")
        };
        assert_eq!(
            (answer.channel.as_str(), answer.correlation_id.as_deref()),
            ("job:limits-result", Some("asked-1"))
        );
        let engines: Vec<&Value> = answer.payload["response"]["limits"]
            .as_array()
            .expect("each engine's")
            .iter()
            .map(|limits| &limits["engine"])
            .collect();
        assert_eq!(
            engines,
            [
                &json!({ "provider": "ollama", "model": "model-1" }),
                &json!({ "provider": "ollama", "model": "model-2" }),
            ]
        );
        stopping.cancel();
    };
    let working = async { tokio::join!(work(&there, CALLED, &engines, &stopping), asking) };
    assert_eq!(before_long(working).await.0, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_cannot_say_what_it_is_called_is_in_trouble_and_claims_nothing() {
    let rig = knowledge_base();
    rig.refuse(
        "principal:profile",
        TransportError::of_status("/bus/emit 503: not now", 503, None),
    );
    let model = Model::finding(&[]);
    let engines = two_engines(&rig, [&model, &model]);
    let stopping = CancellationToken::new();
    assert_eq!(
        before_long(work(&at(&rig), CALLED, &engines, &stopping)).await,
        Err(Unserved::Trouble(
            "what the agent is called could not be said there: /bus/emit 503: not now".to_owned()
        ))
    );
    assert_eq!(sequence(&rig), [] as [&str; 0]);
}

/// The commenter's job never starts, and stalls. The highlighter holds one too,
/// which goes on.
#[tokio::test(start_paused = true)]
async fn what_ends_one_engine_ends_every_other_each_failing_the_job_it_holds_first() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    let model = Model::silent();
    let engines = two_engines(&rig, [&model, &model]);
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let working = work(&there, CALLED, &engines, &stopping);
    let losing = async {
        model.asked(1).await;
        rig.refuse_claims(Some(
            json!({ "code": "unauthorized", "message": "This agent is not a worker" }),
        ));
        rig.announce(&marking("job-2", "commenting"));
    };
    let (ended, ()) = before_long(async { tokio::join!(working, losing) }).await;
    assert!(
        matches!(&ended, Err(Unserved::Refused(said)) if said.contains("unauthorized")),
        "{ended:?}"
    );
    assert_eq!(jobs_of(&rig, "job:fail"), ["job-1"]);
    let told = rig.transport.emitted().len();
    a_little_passes().await;
    assert_eq!(rig.transport.emitted().len(), told);
    assert!(!stopping.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn told_to_stop_every_engine_fails_the_job_it_holds_before_the_agent_s_work_is_over() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    rig.queue(marking("job-2", "commenting"));
    let model = Model::silent();
    let engines = two_engines(&rig, [&model, &model]);
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        model.asked(2).await;
        stopping.cancel();
    };
    let working = async { tokio::join!(work(&there, CALLED, &engines, &stopping), stop) };
    assert_eq!(before_long(working).await.0, Ok(()));
    let mut failed = jobs_of(&rig, "job:fail");
    failed.sort();
    assert_eq!(failed, ["job-1", "job-2"]);
}

/// A row for each way the SDK says a sign-in failed, and which it is by the
/// rule the SDK's own renewal goes by.
#[test]
fn a_sign_in_the_refresh_rule_would_not_try_again_is_a_refusal_and_any_other_is_trouble() {
    let issuer = |status| {
        AgentSignInError::SignIn(SignInError::Refused {
            status,
            message: format!("the issuer answered HTTP {status}"),
        })
    };
    let unanswered = || "it got no answer".to_owned();
    let refused = [
        issuer(401),
        issuer(404),
        AgentSignInError::SignIn(SignInError::Malformed("no token".to_owned())),
        AgentSignInError::Refused { status: 403 },
        AgentSignInError::CredentialRefused { status: 401 },
        AgentSignInError::Malformed("no agent".to_owned()),
    ];
    for failure in refused {
        assert_eq!(unsigned(&failure), Unserved::Refused(failure.to_string()));
    }
    let trouble = [
        issuer(503),
        AgentSignInError::SignIn(SignInError::Unreachable(unanswered())),
        AgentSignInError::Refused { status: 429 },
        AgentSignInError::Refused { status: 502 },
        AgentSignInError::Unreachable(unanswered()),
    ];
    for failure in trouble {
        assert_eq!(unsigned(&failure), Unserved::Trouble(failure.to_string()));
    }
}
