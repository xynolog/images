//! How long a request lasts: a model's limits a minute, and a generation as
//! long as its caller waits.

use std::time::Duration;

use axum::body::Bytes;
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;

use crate::api::{Google, reply};
use crate::clock::{LONG, hurried, settle, soon};
use crate::stand_in::{Answer, Asks, Ended};
use crate::{driver, structured, text};

#[tokio::test(start_paused = true)]
async fn limits_left_unanswered_for_a_minute_are_asked_for_again_three_times_in_all() {
    let played = Google::stood_in().await;
    played.set_model(Answer::Held);
    let client = driver(&played);
    let bounded = tokio::time::timeout(Duration::from_secs(600), client.limits());
    let learned = hurried(LONG, bounded).await.expect("an end to it");
    let failure = learned.expect_err("no limits");
    assert!(
        matches!(failure, InferenceError::ProviderUnanswered(_)),
        "{failure:?}"
    );
    let asked = played.asked_for(Asks::Model);
    let [first, second, third] = &asked[..] else {
        panic!("{} askings", asked.len());
    };
    for between in [second.at - first.at, third.at - second.at] {
        // The minute, and the wait before the next asking.
        let minute = Duration::from_secs(60)..Duration::from_secs(66);
        assert!(minute.contains(&between), "{between:?}");
    }
}

#[tokio::test]
async fn a_generation_waits_as_long_as_its_caller_does() {
    // The API sends nothing, not a header, until the whole answer is written.
    for structures in [false, true] {
        let played = Google::stood_in().await;
        played.script([Answer::Held]);
        let client = driver(&played);
        let generating = tokio::spawn(async move {
            if structures {
                structured(&client).await.map(|array| array.items.len())
            } else {
                text(&client).await.map(|text| text.text.len())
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
        assert!(!generating.is_finished());
        assert!(!played.was_left());
        assert_eq!(played.generations().len(), 1);

        // Nothing goes on being generated for a caller that left.
        generating.abort();
        let ended = soon(generating).await.expect_err("it was left");
        assert!(ended.is_cancelled(), "{ended}");
        soon(played.left()).await;
        assert_eq!(played.generations().len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn an_answer_whose_connection_ends_partway_is_asked_for_again() {
    let played = Google::stood_in().await;
    played.script([Answer::Streamed {
        status: 200,
        pieces: vec![Bytes::from(r#"{"candidates":[{"content":{"pa"#)],
        ended: Ended::Dropped,
    }]);
    played.script([reply("ok")]);
    let answer = hurried(LONG, text(&driver(&played))).await.expect("text");
    assert_eq!(answer.text, "ok");
    assert_eq!(played.generations().len(), 2);
}

#[tokio::test]
async fn two_generations_in_turn_arrive_on_two_connections() {
    // Nothing bounds the wait for one, so one sent on a connection that had died unseen would never end.
    let played = Google::stood_in().await;
    played.script([reply("one"), reply("two")]);
    let client = driver(&played);
    for said in ["one", "two"] {
        assert_eq!(text(&client).await.expect("a text").text, said);
        // A connection that is kept is free again by the next generation.
        settle().await;
    }
    assert_eq!(played.connections(), 2);
}
