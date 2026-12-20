//! The cases, played on Anthropic's API: those of a provider's every
//! generation, and those of when a request is asked again, of a generation
//! answered whole, of one answered as a stream, and of the request that
//! learns a model's limits.

#[path = "../anthropic/api.rs"]
mod api;

use std::time::{Duration, SystemTime};

use axum::body::Bytes;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use tokio::time::Instant;
use xynolog::protocol_data::{
    InferenceDriverCasesAskingsItem, InferenceDriverCasesCountedItem,
    InferenceDriverCasesItemAnswersItem,
};
use xynolog::service_texts::{
    worker_messages_errors_generation_unanswered, worker_messages_errors_limits_refused,
    worker_messages_errors_limits_unanswered, worker_messages_errors_refused,
    worker_messages_errors_wait_stated, worker_messages_said_limits_from_anthropic,
    worker_messages_waits_milliseconds, worker_messages_waits_seconds,
};
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::anthropic::AnthropicInferenceClient;

use crate::clock::{LONG, stepped};
use crate::{cases, counted_model};
use api::{Answer, Anthropic, element, model_info, refused, reply, saying, told};

const MODEL: &str = "claude-x";
const CALLED: &str = "Anthropic";
/// The tokens a generation answered whole asks for here, and one streamed.
const WHOLE: u64 = 100;
const STREAMED: u64 = 64_000;

/// A step of the clock where a wait may be about to end.
const SHORT: Duration = Duration::from_millis(25);

fn client(model: &str, played: &Anthropic) -> AnthropicInferenceClient {
    AnthropicInferenceClient::new(model, &played.origin, "played").expect("a client is made")
}

/// How the generation of `case` ended.
pub async fn counted(case: &InferenceDriverCasesCountedItem) -> Result<(), InferenceError> {
    let played = Anthropic::stood_in().await;
    match (case.fails.as_deref(), case.detail.as_deref()) {
        (None, None) => played.script([reply(if case.structured { "[]" } else { "ok" })]),
        (Some("unreadable"), Some("empty")) => played.script([reply("")]),
        (Some("unreadable"), Some("not-an-object")) => played.script([Answer::Said {
            status: 200,
            headers: Vec::new(),
            body: Bytes::from("<html>"),
        }]),
        (Some("unreadable"), Some("not-json")) => played.script([reply("I found three.")]),
        (Some("unreadable"), Some("not-array")) => played.script([reply("{}")]),
        (Some("withheld"), None) => played.script([reply("").stopped(Some("refusal"))]),
        (Some("refused"), None) => played.script(vec![refused(529, "not now"); 3]),
        (Some("wait-stated"), None) => {
            played.script([told(429, "not now", &[("retry-after", "121")])]);
        }
        (Some("generation-unanswered"), None) => {
            played.script([Answer::HungUp, Answer::HungUp, Answer::HungUp]);
        }
        (Some("no-structured-outputs"), None) => {
            let mut info = model_info(200_000, 64_000);
            info["capabilities"] = Value::Null;
            played.set_model(saying(200, &info));
        }
        other => panic!(
            "{}: nothing is played that ends it so: {other:?}",
            case.name
        ),
    }
    let client = client(&counted_model(&case.name), &played);
    if case.structured {
        let element = element();
        let array = client.generate_structured("p", WHOLE, 0.0, &element);
        array.await.map(drop)
    } else {
        client.generate_text("p", WHOLE, 0.0).await.map(drop)
    }
}

/// What is asked, and asked again.
#[derive(Debug, Clone, Copy)]
enum Asks {
    Whole,
    Streamed,
    Limits,
}

/// What an asking is refused in, where its case states no body.
const SAID: &str = "what the provider said";

/// The one refusal a case states: its status, its headers, and the words of
/// its body.
struct Refused {
    status: u16,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Refused {
    fn of(status: i64, stated: &InferenceDriverCasesItemAnswersItem) -> Refused {
        let date = stated.date_in.map(|seconds| {
            let moment = Timestamp::try_from(SystemTime::now()).expect("now")
                + SignedDuration::from_secs(seconds);
            moment.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string()
        });
        let headers = stated.headers.iter().flatten().map(|(name, value)| {
            let value = match &date {
                Some(date) => value.replace("{date}", date),
                None => value.clone(),
            };
            (name.clone(), value)
        });
        Refused {
            status: u16::try_from(status).expect("a status"),
            headers: headers.collect(),
            body: match &stated.body {
                Some(body) => json!(body),
                None => json!({"error": {"message": SAID}}),
            },
        }
    }

    fn answer(&self) -> Answer {
        Answer::Said {
            status: self.status,
            headers: self.headers.clone(),
            body: Bytes::from(self.body.to_string()),
        }
    }

    /// What a failure says of it, where it is not `waited` for.
    fn words(&self, asks: Asks, waited: bool) -> String {
        let message = self.body["error"]["message"].as_str().expect("a message");
        let status = self.status.to_string();
        let refusal = match asks {
            Asks::Whole | Asks::Streamed => {
                worker_messages_errors_refused(CALLED, &status, message)
            }
            Asks::Limits => {
                let source = worker_messages_said_limits_from_anthropic();
                worker_messages_errors_limits_refused(MODEL, &source, &status, message)
            }
        };
        if waited {
            return refusal;
        }
        let stated = |name: &str| self.headers.iter().find(|(stated, _)| stated == name);
        let said = match (stated("retry-after-ms"), stated("retry-after")) {
            (Some((_, milliseconds)), _) => worker_messages_waits_milliseconds(milliseconds),
            (None, Some((_, seconds))) => worker_messages_waits_seconds(seconds),
            (None, None) => panic!("the refusal states no wait"),
        };
        worker_messages_errors_wait_stated(&refusal, &said)
    }
}

fn milliseconds(stated: i64) -> Duration {
    Duration::from_millis(stated.try_into().expect("a wait"))
}

/// When each asking of what `played` was asked for arrived.
fn arrivals(played: &Anthropic, asks: Asks) -> Vec<Instant> {
    let asked = match asks {
        Asks::Whole | Asks::Streamed => played.messages(),
        Asks::Limits => played.retrievals(),
    };
    asked.iter().map(|asked| asked.at).collect()
}

/// Runs `case`, with a generation or a model's limits asked for.
async fn asked_again(case: &InferenceDriverCasesAskingsItem, asks: Asks) {
    let told = format!("{}, {asks:?}", case.name);
    let played = Anthropic::stood_in().await;
    let mut last = None;
    for stated in &case.answers {
        let answer = match stated.status {
            None => Some(Answer::HungUp),
            Some(200) => None,
            Some(status) => {
                let refused = Refused::of(status, stated);
                let answer = refused.answer();
                last = Some(refused);
                Some(answer)
            }
        };
        match (answer, asks) {
            (Some(answer), Asks::Limits) => played.script_models([answer]),
            (Some(answer), _) => played.script([answer]),
            (None, Asks::Limits) => {
                played.script_models([saying(200, &model_info(200_000, 64_000))]);
            }
            (None, _) => played.script([reply("ok")]),
        }
    }
    let client = client(MODEL, &played);
    let asking = async {
        match asks {
            Asks::Whole => client.generate_text("p", WHOLE, 0.0).await.map(drop),
            Asks::Streamed => client.generate_text("p", STREAMED, 0.0).await.map(drop),
            Asks::Limits => client.limits().await.map(drop),
        }
    };
    // By large steps while the wait has long to go, and by small ones from a second before it may end.
    let step = || {
        let arrived = arrivals(&played, asks);
        let waited = arrived.last().map(Instant::elapsed);
        let least = arrived
            .len()
            .checked_sub(1)
            .and_then(|asked| case.least_waits_ms.get(asked));
        match (waited, least) {
            (Some(waited), Some(least))
                if waited + Duration::from_secs(1) < milliseconds(*least) =>
            {
                LONG
            }
            _ => SHORT,
        }
    };
    let ended = stepped(step, asking).await;

    let arrived = arrivals(&played, asks);
    assert_eq!(arrived.len(), case.answers.len(), "{told}: how often");
    let waits: Vec<Duration> = arrived.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(waits.len(), case.least_waits_ms.len(), "{told}");
    for (wait, least) in waits.iter().zip(&case.least_waits_ms) {
        assert!(*wait >= milliseconds(*least), "{told}: {waits:?}");
    }
    if let Some(most_waits_ms) = &case.most_waits_ms {
        assert_eq!(waits.len(), most_waits_ms.len(), "{told}");
        for (wait, most) in waits.iter().zip(most_waits_ms) {
            assert!(*wait <= milliseconds(*most), "{told}: {waits:?}");
        }
    }

    let refused = || last.as_ref().expect("a refusal");
    match (case.fails.as_deref(), ended) {
        (None, Ok(())) => {}
        (Some(row @ ("refused" | "wait-stated")), Err(InferenceError::ProviderStatus(failed))) => {
            assert_eq!(failed.status, refused().status, "{told}");
            let words = refused().words(asks, row == "refused");
            assert_eq!(failed.to_string(), words, "{told}");
        }
        (Some("generation-unanswered"), Err(InferenceError::ProviderUnanswered(failed))) => {
            let words = match asks {
                Asks::Whole | Asks::Streamed => {
                    worker_messages_errors_generation_unanswered(MODEL, CALLED)
                }
                Asks::Limits => worker_messages_errors_limits_unanswered(
                    MODEL,
                    &worker_messages_said_limits_from_anthropic(),
                ),
            };
            assert_eq!(failed.to_string(), words, "{told}");
        }
        (fails, ended) => panic!("{told}: {ended:?}, where the case fails by {fails:?}"),
    }
}

/// Runs every case that is so of this provider.
async fn each_asked_again(asks: Asks) {
    let mut run = 0;
    for case in cases().askings {
        // One of another provider's alone is that provider's to run.
        if case.provider.is_none() {
            asked_again(&case, asks).await;
            run += 1;
        }
    }
    assert!(run > 0, "the table states no case of every provider");
}

#[tokio::test(start_paused = true)]
async fn a_generation_answered_whole_is_asked_again_as_each_case_states() {
    each_asked_again(Asks::Whole).await;
}

#[tokio::test(start_paused = true)]
async fn a_generation_answered_as_a_stream_is_asked_again_as_each_case_states() {
    each_asked_again(Asks::Streamed).await;
}

#[tokio::test(start_paused = true)]
async fn a_models_limits_are_asked_for_again_as_each_case_states() {
    each_asked_again(Asks::Limits).await;
}
