//! What a service connects to as it starts: what answers within the minute
//! is answered, what does not is refused by name and given up.

use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;
use xynolog_service::connect::connected;

#[path = "support/pass_time.rs"]
mod pass_time;
#[path = "support/turns.rs"]
mod turns;
use pass_time::pass_time;
use turns::turns;

#[tokio::test(start_paused = true)]
async fn what_answers_within_the_minute_is_answered() {
    let (answer, answered) = oneshot::channel();
    let waited = tokio::spawn(connected("graph database", async move {
        answered.await.expect("it is answered")
    }));
    turns().await;
    // Short of the minute it is still waited for, and what it then answers is answered.
    pass_time(Duration::from_secs(59), Duration::from_secs(1)).await;
    assert!(!waited.is_finished());
    answer.send("connected").expect("it is waited for");
    assert_eq!(waited.await.expect("the wait ends"), Ok("connected"));
}

/// What a connection that is waited on says once it is given up.
struct GivenUp(Arc<Mutex<Vec<&'static str>>>);

impl Drop for GivenUp {
    fn drop(&mut self) {
        self.0.lock().expect("given up").push("dropped");
    }
}

#[tokio::test(start_paused = true)]
async fn what_does_not_answer_within_the_minute_is_refused_by_name_and_given_up() {
    let given_up = Arc::new(Mutex::new(Vec::new()));
    let connecting = {
        let given_up = GivenUp(given_up.clone());
        async move {
            let _given_up = given_up;
            std::future::pending::<()>().await;
        }
    };
    let waited = tokio::spawn(connected("graph database", connecting));
    turns().await;
    pass_time(Duration::from_secs(59), Duration::from_secs(1)).await;
    assert!(!waited.is_finished());
    assert!(given_up.lock().expect("given up").is_empty());
    pass_time(Duration::from_secs(2), Duration::from_secs(1)).await;
    assert!(waited.is_finished());
    let refused = waited
        .await
        .expect("the wait ends")
        .expect_err("it is refused");
    assert_eq!(
        refused.to_string(),
        "The graph database did not answer within 60 seconds"
    );
    // What was waited for was dropped where it waited: nothing of it is left running.
    assert_eq!(*given_up.lock().expect("given up"), ["dropped"]);
}
