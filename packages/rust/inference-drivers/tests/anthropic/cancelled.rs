//! A caller that leaves: its request is closed and asked no more, and what
//! others wait for of the same discovery goes on.

use crate::api::{Anthropic, model_info};
use crate::stand_in::{Answer, Asks, saying};
use crate::{STREAMED, WHOLE, driver, soon, structured, text};
use xynolog_inference::client::InferenceClient;

#[tokio::test]
async fn a_generation_its_caller_leaves_closes_its_connection_and_is_not_asked_again() {
    for (structures, max_tokens) in [(false, WHOLE), (true, WHOLE), (true, STREAMED)] {
        let played = Anthropic::stood_in().await;
        played.script([Answer::Held]);
        let client = driver(&played);
        // An array asks of the model first.
        let arrivals = if structures { 2 } else { 1 };
        soon(async {
            tokio::select! {
                () = async {
                    if structures {
                        let _ = structured(&client, max_tokens).await;
                    } else {
                        let _ = text(&client, max_tokens).await;
                    }
                } => panic!("a held generation ended"),
                () = played.arrived(arrivals) => {}
            }
        })
        .await;
        soon(played.left()).await;
        // Long enough for a first wait to have passed, had it been waited.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(played.generations().len(), 1);
    }
}

#[tokio::test]
async fn a_caller_that_leaves_while_the_model_is_learned_of_leaves_the_others_to_learn() {
    let played = Anthropic::stood_in().await;
    played.set_model(Answer::Held);
    let client = driver(&played);
    // The one that asked first, and so began the discovery, is the one that leaves.
    soon(async {
        tokio::select! {
            _ = structured(&client, WHOLE) => panic!("a held discovery ended"),
            () = played.arrived(1) => {}
        }
    })
    .await;
    let learned = soon(async {
        let staying = client.limits();
        let releasing = async {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            assert!(!played.was_left(), "the discovery left with its caller");
            played.release(saying(200, &model_info(200_000, 64_000)));
        };
        tokio::join!(staying, releasing).0
    })
    .await;
    assert_eq!(learned.expect("limits").wire.context_tokens, 200_000);
    assert_eq!(played.asked_for(Asks::Model).len(), 1);
    assert!(played.generations().is_empty());
}
