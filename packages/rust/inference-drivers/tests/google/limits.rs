//! The limits Google states of a model, learned once for every caller.

use xynolog::types::InferenceLimits;
use xynolog_inference::catalogue::ModelFacts;
use xynolog_inference::client::{InferenceClient, Limits};

use crate::api::{Google, model_info, reply};
use crate::clock::soon;
use crate::stand_in::{Answer, Asks, saying};
use crate::{driver, facts, text, told_of};

/// Limits of `context` tokens read and `output` written, of a model that
/// takes a temperature where `accepts_temperature` says.
fn limits(context: u64, output: u64, accepts_temperature: Option<bool>) -> Limits {
    Limits {
        wire: InferenceLimits {
            accepts_temperature,
            ..InferenceLimits::new(context, output)
        },
        output_tokens_per_hour: None,
    }
}

#[tokio::test]
async fn callers_that_ask_at_once_share_one_discovery_whose_answer_is_kept() {
    let played = Google::stood_in().await;
    let client = driver(&played);
    let (one, another) = tokio::join!(client.limits(), client.limits());
    let later = client.limits().await;
    for learned in [one, another, later] {
        assert_eq!(
            learned.expect("limits"),
            limits(1_048_576, 65_536, Some(true))
        );
    }
    assert_eq!(played.whats(), ["GET /v1beta/models/gemini-x"]);
}

#[tokio::test]
async fn whether_the_model_takes_a_temperature_is_the_catalogues_word_whatever_the_api_says_of_one()
{
    // What the stand-in states of every model has a temperature in it.
    for accepts_temperature in [Some(true), Some(false), None] {
        let played = Google::stood_in().await;
        let facts = ModelFacts {
            accepts_temperature,
            ..facts()
        };
        let learned = told_of(&played, &facts).limits().await.expect("limits");
        assert_eq!(learned, limits(1_048_576, 65_536, accepts_temperature));
    }
}

#[tokio::test]
async fn limits_that_could_not_be_learned_are_asked_for_again_by_the_next_caller() {
    let played = Google::stood_in().await;
    played.script_models([Google::refused(404, "no such model")]);
    let client = driver(&played);
    client.limits().await.expect_err("no limits");
    let learned = client.limits().await.expect("limits");
    assert_eq!(learned, limits(1_048_576, 65_536, Some(true)));
    assert_eq!(played.asked_for(Asks::Model).len(), 2);
}

#[tokio::test]
async fn a_generation_waits_for_no_limits() {
    let played = Google::stood_in().await;
    played.script([reply("ok")]);
    text(&driver(&played)).await.expect("a text");
    assert!(played.asked_for(Asks::Model).is_empty());
}

#[tokio::test]
async fn a_caller_that_leaves_while_the_limits_are_learned_leaves_the_others_to_learn() {
    let played = Google::stood_in().await;
    played.set_model(Answer::Held);
    let client = driver(&played);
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
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            assert!(!played.was_left(), "the discovery left with its caller");
            played.release(saying(200, &model_info(2000, 200)));
        };
        tokio::join!(staying, releasing).0
    })
    .await;
    assert_eq!(learned.expect("limits"), limits(2000, 200, Some(true)));
    assert_eq!(played.asked_for(Asks::Model).len(), 1);
}
