//! What Protocol's table does not state of a provider a model catalogue
//! tells of, and is so of each: how long a generation lasts, what it is sent
//! on and with, and what callers share of the request that learns a model's
//! limits, where its API has one.

use std::time::Duration;

use axum::body::Bytes;
use serde_json::json;
use xynolog::types::{Engine, InferenceProvider};
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::factory::{InferenceDriver, create_inference_client};

use crate::catalogue::catalogue;
use crate::clock::{LONG, at_once, hurried, settle, soon};
use crate::hosted::{KEY, Provider, client};
use crate::stand_in::{Answer, Api, Asks, Ended, StandIn, element, saying};
use crate::{cases, named, played_on};

/// The client of `P`'s model, asking `origin` with the key `api_key`.
fn keyed<P: Provider>(origin: &str, api_key: &str) -> InferenceDriver {
    let engine = Engine {
        provider: P::PROVIDER,
        model: P::MODEL.to_owned(),
    };
    create_inference_client(&engine, origin, Some(api_key), catalogue()).expect("a client is made")
}

/// The text `client` is asked for.
async fn text(client: &InferenceDriver) -> Result<String, InferenceError> {
    let answer = client.generate_text("p", 100, 0.0).await?;
    Ok(answer.text)
}

/// How many elements are in the array `client` is asked for.
async fn structured(client: &InferenceDriver) -> Result<usize, InferenceError> {
    let array = client
        .generate_structured("p", 100, 0.0, &element())
        .await?;
    Ok(array.items.len())
}

/// `$run`, with `$P` each provider a model catalogue tells of that has a
/// driver.
macro_rules! of_each {
    ($P:ident => $run:expr) => {
        for provider in cases().providers.into_keys().map(named) {
            played_on!(provider, "what is so of each", $P => $run);
        }
    };
}

#[tokio::test]
async fn a_generation_waits_as_long_as_its_caller_does() {
    of_each!(P => for structures in [false, true] {
        waits_for_its_caller::<P>(structures).await;
    });
}

async fn waits_for_its_caller<P: Provider>(structures: bool) {
    // The API sends nothing, not a header, until the whole answer is written.
    let played = StandIn::<P>::stood_in().await;
    played.script([Answer::Held]);
    let client = client::<P>(P::MODEL, &played.origin);
    let generating = tokio::spawn(async move {
        if structures {
            structured(&client).await.map(drop)
        } else {
            text(&client).await.map(drop)
        }
    });
    soon(played.arrived(1)).await;
    tokio::time::pause();
    for _ in 0..72 {
        tokio::time::advance(Duration::from_secs(100)).await;
        // A blocking task in flight keeps a paused clock from moving by itself.
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(2)))
            .await
            .expect("a moment passes");
    }
    tokio::time::resume();
    assert!(!generating.is_finished(), "{:?}", P::PROVIDER);
    assert!(!played.was_left(), "{:?}", P::PROVIDER);
    assert_eq!(played.generations().len(), 1, "{:?}", P::PROVIDER);

    // Nothing goes on being generated for a caller that left.
    generating.abort();
    let ended = soon(generating).await.expect_err("it was left");
    assert!(ended.is_cancelled(), "{ended}");
    soon(played.left()).await;
    assert_eq!(played.generations().len(), 1, "{:?}", P::PROVIDER);
}

#[tokio::test(start_paused = true)]
async fn an_answer_whose_connection_ends_partway_is_asked_for_again() {
    of_each!(P => {
        let played = StandIn::<P>::stood_in().await;
        played.script([Answer::Streamed {
            status: 200,
            pieces: vec![Bytes::from(r#"{"an":"answer","that"#)],
            ended: Ended::Dropped,
        }]);
        played.script([P::reply("ok")]);
        let client = client::<P>(P::MODEL, &played.origin);
        assert_eq!(hurried(LONG, text(&client)).await.expect("a text"), "ok");
        assert_eq!(played.generations().len(), 2, "{:?}", P::PROVIDER);
    });
}

#[tokio::test]
async fn two_generations_in_turn_arrive_on_two_connections() {
    // Nothing bounds the wait for one, so one sent on a connection that had died unseen would never end.
    of_each!(P => {
        let played = StandIn::<P>::stood_in().await;
        played.script([P::reply("one"), P::reply("two")]);
        let client = client::<P>(P::MODEL, &played.origin);
        for said in ["one", "two"] {
            assert_eq!(text(&client).await.expect("a text"), said);
            // A connection that is kept is free again by the next generation.
            settle().await;
        }
        assert_eq!(played.connections(), 2, "{:?}", P::PROVIDER);
    });
}

#[tokio::test(start_paused = true)]
async fn a_key_no_request_can_carry_fails_each_request_at_once_and_is_said_by_none() {
    of_each!(P => {
        let played = StandIn::<P>::stood_in().await;
        let client = keyed::<P>(&played.origin, "played\nkey");
        // None waits to be asked again.
        let mut failures = vec![at_once(text(&client)).await.expect_err("no text")];
        if P::model().is_some() {
            failures.push(at_once(client.limits()).await.expect_err("no limits"));
        }
        for failure in failures {
            assert!(
                matches!(failure, InferenceError::ProviderUnanswered(_)),
                "{:?}: {failure:?}",
                P::PROVIDER
            );
            for said in [xynolog_logging::chain(&failure), format!("{failure:?}")] {
                assert!(!said.contains("played\n") && !said.contains("played\\n"));
            }
        }
        assert!(played.asked().is_empty(), "{:?}", P::PROVIDER);
    });
}

#[tokio::test]
async fn the_address_of_an_engine_may_end_in_a_slash() {
    of_each!(P => {
        let played = StandIn::<P>::stood_in().await;
        let mut asked = Vec::new();
        for address in [played.origin.clone(), format!("{}/", played.origin)] {
            let client = keyed::<P>(&address, KEY);
            played.script([P::reply("ok")]);
            text(&client).await.expect("a text");
            client.limits().await.expect("limits");
            let whats = played.whats();
            asked.push(whats[asked.iter().map(Vec::len).sum()..].to_vec());
        }
        assert_eq!(asked[0], asked[1], "{:?}", P::PROVIDER);
    });
}

#[tokio::test]
async fn an_array_whose_element_cannot_be_sent_is_asked_nothing_of() {
    let element =
        json!({"type": "object", "properties": {"exact": {"type": "string", "minLength": 1}}});
    let element = element.as_object().expect("a schema");
    of_each!(P => {
        let played = StandIn::<P>::stood_in().await;
        let client = client::<P>(P::MODEL, &played.origin);
        let unsent = client.generate_structured("p", 100, 0.0, element).await;
        match unsent.expect_err("no array") {
            InferenceError::ElementSchema(unsent) => {
                assert!(unsent.to_string().contains("`minLength`"), "{unsent}");
            }
            other => panic!("{:?}: {other:?}", P::PROVIDER),
        }
        assert!(played.asked().is_empty(), "{:?}", P::PROVIDER);
    });
}

/// `$run`, with `$P` each of those whose API states a model's limits.
macro_rules! of_each_that_states_limits {
    ($P:ident => $run:expr) => {
        of_each!($P => if $P::model().is_some() {
            $run
        });
    };
}

#[tokio::test]
async fn callers_that_ask_at_once_share_one_discovery_whose_answer_is_kept() {
    of_each_that_states_limits!(P => {
        let played = StandIn::<P>::stood_in().await;
        let client = client::<P>(P::MODEL, &played.origin);
        let (one, another) = tokio::join!(client.limits(), client.limits());
        let one = one.expect("limits");
        assert_eq!(another.expect("limits"), one);
        assert_eq!(client.limits().await.expect("limits"), one);
        assert_eq!(played.asked().len(), 1, "{:?}", P::PROVIDER);
    });
}

#[tokio::test]
async fn limits_that_could_not_be_learned_are_asked_for_again_by_the_next_caller() {
    of_each_that_states_limits!(P => {
        let played = StandIn::<P>::stood_in().await;
        played.script_models([StandIn::<P>::refused(404, "no such model")]);
        let client = client::<P>(P::MODEL, &played.origin);
        client.limits().await.expect_err("no limits");
        client.limits().await.expect("limits");
        assert_eq!(played.asked_for(Asks::Model).len(), 2, "{:?}", P::PROVIDER);
    });
}

#[tokio::test]
async fn a_generation_waits_for_no_limits() {
    of_each_that_states_limits!(P => {
        let played = StandIn::<P>::stood_in().await;
        played.script([P::reply("ok")]);
        text(&client::<P>(P::MODEL, &played.origin)).await.expect("a text");
        assert!(played.asked_for(Asks::Model).is_empty(), "{:?}", P::PROVIDER);
    });
}

#[tokio::test]
async fn a_caller_that_leaves_while_the_limits_are_learned_leaves_the_others_to_learn() {
    of_each_that_states_limits!(P => {
        let played = StandIn::<P>::stood_in().await;
        played.set_model(Answer::Held);
        let client = client::<P>(P::MODEL, &played.origin);
        // The one that asked first, and so began the discovery, is the one that leaves.
        soon(async {
            tokio::select! {
                _ = client.limits() => panic!("a held discovery ended"),
                () = played.arrived(1) => {}
            }
        })
        .await;
        let learned = soon(async {
            let staying = client.limits();
            let releasing = async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                assert!(!played.was_left(), "the discovery left with its caller");
                played.release(saying(200, &P::model().expect("what the API states")));
            };
            tokio::join!(staying, releasing).0
        })
        .await;
        learned.expect("limits");
        assert_eq!(played.asked_for(Asks::Model).len(), 1, "{:?}", P::PROVIDER);
    });
}
