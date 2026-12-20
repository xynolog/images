//! How long each asking lasts: ten minutes from the last the API said, and
//! no bound on the whole of an answer.

use std::time::Duration;

use serde_json::json;

use crate::api::{Anthropic, reply, slowly};
use crate::stand_in::Answer;
use crate::{MODEL, STREAMED, WHOLE, driver, soon, text};

/// Move the clock ahead, `steps` times by fifty seconds, with a moment of
/// real time after each for what came due to run and to be read.
async fn pass(steps: u32) {
    tokio::time::pause();
    for _ in 0..steps {
        tokio::time::advance(Duration::from_secs(50)).await;
        // A blocking task in flight keeps a paused clock from moving by itself.
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(2)))
            .await
            .expect("a moment passes");
    }
    tokio::time::resume();
}

#[tokio::test]
async fn an_asking_left_unanswered_for_ten_minutes_is_ended_and_asked_again() {
    for max_tokens in [WHOLE, STREAMED] {
        let played = Anthropic::stood_in().await;
        played.script([Answer::Held]);
        played.script([reply("at last")]);
        let client = driver(&played);
        let asking = tokio::spawn(async move { text(&client, max_tokens).await });
        soon(played.arrived(1)).await;

        pass(11).await;
        assert!(!played.was_left(), "{max_tokens}");
        assert_eq!(played.generations().len(), 1, "{max_tokens}");

        pass(2).await;
        let answer = soon(asking).await.expect("the asking");
        assert_eq!(answer.expect("a text").text, "at last", "{max_tokens}");
        assert!(played.was_left(), "{max_tokens}");
        assert_eq!(played.generations().len(), 2, "{max_tokens}");
    }
}

#[tokio::test]
async fn an_answer_lasts_as_long_as_it_goes_on_being_written() {
    let played = Anthropic::stood_in().await;
    let events = reply("at last").events(&json!(MODEL));
    // Never ten minutes of silence, and more than an hour in all.
    played.script([slowly(&events, Duration::from_secs(480))]);
    let client = driver(&played);
    let asking = tokio::spawn(async move { text(&client, STREAMED).await });
    soon(played.arrived(1)).await;

    // Ten steps a silence, and some over.
    pass(12 * events.len() as u32).await;
    let answer = soon(asking).await.expect("the asking");
    assert_eq!(answer.expect("a text").text, "at last");
    assert_eq!(played.generations().len(), 1);
}
