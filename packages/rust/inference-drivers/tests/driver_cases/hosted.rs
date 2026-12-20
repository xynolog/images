//! The cases of every hosted provider, played on the API of one, whichever
//! it is: those of a generation's outcome, and those of when a request is
//! asked again, of a generation and of the request that learns a model's
//! limits.
//!
//! Each provider's client is the factory's, as a service's is.

use std::time::{Duration, SystemTime};

use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use tokio::time::Instant;
use xynolog::protocol_data::{
    InferenceDriverCasesAskingsItem, InferenceDriverCasesCountedItem,
    InferenceDriverCasesItemAnswersItem, inference_provider_keys,
};
use xynolog::service_texts::{
    worker_messages_errors_generation_unanswered, worker_messages_errors_limits_refused,
    worker_messages_errors_limits_unanswered, worker_messages_errors_refused,
    worker_messages_errors_wait_stated, worker_messages_waits_delay,
    worker_messages_waits_milliseconds, worker_messages_waits_seconds,
};
use xynolog::types::{Engine, InferenceProvider};
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::factory::{InferenceDriver, create_inference_client};

use crate::clock::{LONG, stepped};
use crate::stand_in::{Answer, Api, Asks, StandIn, element, page, saying};
use crate::{cases, catalogue::catalogue, counted_model, named, protocol};

/// No key of any provider's.
pub const KEY: &str = "played";

/// The tokens a generation asks for where nothing turns on it.
const SOME: u64 = 100;

/// A step of the clock where a wait may be about to end.
const SHORT: Duration = Duration::from_millis(25);

/// A provider the cases are played on.
pub trait Provider: Api {
    const PROVIDER: InferenceProvider;

    /// A model of it that holds a reply to a schema.
    const MODEL: &'static str;

    /// The text of an answer that holds no element of the array asked for.
    const NO_ELEMENT: &'static str = "[]";

    /// A reply of `text`, which ended its turn.
    fn reply(text: &str) -> Self::Reply;

    /// Scripts `played` with what ends a generation by the row `fails`, with
    /// `detail`, in a way that is this provider's own, and says whether
    /// there is one.
    fn ends(played: &StandIn<Self>, fails: &str, detail: Option<&str>) -> bool;
}

/// The client of `model` the factory makes, asking `origin`.
pub fn client<P: Provider>(model: &str, origin: &str) -> InferenceDriver {
    let engine = Engine {
        provider: P::PROVIDER,
        model: model.to_owned(),
    };
    create_inference_client(&engine, origin, Some(KEY), catalogue())
        .unwrap_or_else(|refusal| panic!("no client of {model}: {refusal}"))
}

/// How the generation of `case` ended.
pub async fn counted<P: Provider>(
    case: &InferenceDriverCasesCountedItem,
) -> Result<(), InferenceError> {
    let played = StandIn::<P>::stood_in().await;
    let reply = |text: &str| played.script([P::reply(text)]);
    match (case.fails.as_deref(), case.detail.as_deref()) {
        (None, None) => reply(if case.structured { P::NO_ELEMENT } else { "ok" }),
        (Some("unreadable"), Some("empty")) => reply(""),
        (Some("unreadable"), Some("not-an-object")) => played.script([page(200, "<html>")]),
        (Some("unreadable"), Some("not-json")) => reply("I found three."),
        (Some("unreadable"), Some("not-array")) => reply("{}"),
        (Some("refused"), None) => {
            played.script(vec![StandIn::<P>::refused(529, "not now"); 3]);
        }
        (Some("wait-stated"), None) => {
            let told = StandIn::<P>::told(429, "not now", &[("retry-after", "121")]);
            played.script([told]);
        }
        (Some("generation-unanswered"), None) => {
            played.script([Answer::HungUp, Answer::HungUp, Answer::HungUp]);
        }
        (fails, detail) => assert!(
            fails.is_some_and(|fails| P::ends(&played, fails, detail)),
            "{}: nothing is played that ends it so: {fails:?}, {detail:?}",
            case.name
        ),
    }
    let client = client::<P>(&counted_model(&case.name), &played.origin);
    if case.structured {
        let element = element();
        let array = client.generate_structured("p", SOME, 0.0, &element);
        array.await.map(drop)
    } else {
        client.generate_text("p", SOME, 0.0).await.map(drop)
    }
}

/// What is asked, and asked again.
#[derive(Debug)]
pub enum Asking {
    /// A generation of so many tokens, which some answer as a stream.
    Generation(u64),
    /// What a model's limits are, of what states them, as Protocol calls it.
    #[cfg_attr(
        not(any(feature = "anthropic", feature = "google", feature = "together")),
        expect(dead_code, reason = "only these providers are asked for limits")
    )]
    Limits(String),
}

impl Asking {
    fn asks(&self) -> Asks {
        match self {
            Asking::Generation(_) => Asks::Generation,
            Asking::Limits(_) => Asks::Model,
        }
    }
}

/// What an asking is refused in, where its case states no body.
const SAID: &str = "what the provider said";

/// The one refusal a case states: its status, its headers, and its body.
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
            body: self.body.to_string().into(),
        }
    }

    /// The wait it states, in the words a failure that waits none of it says
    /// it in.
    fn wait(&self) -> String {
        let stated = |name: &str| {
            let mut headers = self.headers.iter();
            Some(&*headers.find(|(stated, _)| stated == name)?.1)
        };
        let in_body = || {
            let details = self.body["error"]["details"].as_array()?;
            details.iter().find_map(|each| each["retryDelay"].as_str())
        };
        if let Some(milliseconds) = stated("retry-after-ms") {
            worker_messages_waits_milliseconds(milliseconds)
        } else if let Some(seconds) = stated("retry-after") {
            worker_messages_waits_seconds(seconds)
        } else {
            worker_messages_waits_delay(in_body().expect("a wait the refusal states"))
        }
    }

    /// What a failure says of it, where it is not `waited` for.
    fn words<P: Provider>(&self, asking: &Asking, waited: bool) -> String {
        let message = self.body["error"]["message"].as_str().expect("a message");
        let status = self.status.to_string();
        let refusal = match asking {
            Asking::Generation(_) => {
                worker_messages_errors_refused(&called::<P>(), &status, message)
            }
            Asking::Limits(source) => {
                worker_messages_errors_limits_refused(P::MODEL, source, &status, message)
            }
        };
        if waited {
            refusal
        } else {
            worker_messages_errors_wait_stated(&refusal, &self.wait())
        }
    }
}

/// What Protocol calls the provider.
fn called<P: Provider>() -> String {
    let keys = inference_provider_keys(&protocol()).expect("Protocol's provider-keys table");
    keys.providers[&P::PROVIDER].called.clone()
}

fn milliseconds(stated: i64) -> Duration {
    Duration::from_millis(stated.try_into().expect("a wait"))
}

/// When each asking of what `played` was asked for arrived.
fn arrivals<P: Provider>(played: &StandIn<P>, asking: &Asking) -> Vec<Instant> {
    let asked = played.asked_for(asking.asks());
    asked.iter().map(|asked| asked.at).collect()
}

/// Runs `case`, with a generation or a model's limits asked for.
async fn asked_again<P: Provider>(case: &InferenceDriverCasesAskingsItem, asking: &Asking) {
    let told = format!("{}, {asking:?}", case.name);
    let played = StandIn::<P>::stood_in().await;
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
        match (answer, asking) {
            (Some(answer), Asking::Limits(_)) => played.script_models([answer]),
            (Some(answer), Asking::Generation(_)) => played.script([answer]),
            (None, Asking::Limits(_)) => {
                let stated = P::model().expect("what the API states of a model");
                played.script_models([saying(200, &stated)]);
            }
            (None, Asking::Generation(_)) => played.script([P::reply("ok")]),
        }
    }
    let client = client::<P>(P::MODEL, &played.origin);
    let asked = async {
        match asking {
            Asking::Generation(tokens) => client.generate_text("p", *tokens, 0.0).await.map(drop),
            Asking::Limits(_) => client.limits().await.map(drop),
        }
    };
    // By large steps while the wait has long to go, and by small ones from a second before it may end.
    let step = || {
        let arrived = arrivals(&played, asking);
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
    let ended = stepped(step, asked).await;

    let arrived = arrivals(&played, asking);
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
            let words = refused().words::<P>(asking, row == "refused");
            assert_eq!(failed.to_string(), words, "{told}");
        }
        (Some("generation-unanswered"), Err(InferenceError::ProviderUnanswered(failed))) => {
            let words = match asking {
                Asking::Generation(_) => {
                    worker_messages_errors_generation_unanswered(P::MODEL, &called::<P>())
                }
                Asking::Limits(source) => {
                    worker_messages_errors_limits_unanswered(P::MODEL, source)
                }
            };
            assert_eq!(failed.to_string(), words, "{told}");
        }
        (fails, ended) => panic!("{told}: {ended:?}, where the case fails by {fails:?}"),
    }
}

/// Runs every case that is so of this provider: those of every provider's,
/// and those that name it.
pub async fn each_asked_again<P: Provider>(asking: &Asking) {
    let mut run = 0;
    for case in cases().askings {
        if case
            .provider
            .is_none_or(|provider| named(provider) == P::PROVIDER)
        {
            asked_again::<P>(&case, asking).await;
            run += 1;
        }
    }
    assert!(run > 0, "the table states no case of every provider");
}
