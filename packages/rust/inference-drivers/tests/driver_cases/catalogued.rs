//! The cases of a provider a model catalogue tells of, played on the API of
//! one, whichever it is: the model no client is made for (`unmade`), what
//! learning a model's limits asks and makes of the answer (`limits`), the
//! one request a generation posts (`requests`), what is made of an answer
//! (`answers`), and what is so of every request (`providers`).

use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::time::Instant;
use xynolog::protocol_data::{
    InferenceDriverCasesAnswersItem, InferenceDriverCasesElements, InferenceDriverCasesFailure,
    InferenceDriverCasesLimitsItem, InferenceDriverCasesProvidersValue,
    InferenceDriverCasesRequestsItem, InferenceDriverCasesService, InferenceDriverCasesUnmadeItem,
};
use xynolog::service_tables::{librarian_answer_formats, worker_answer_formats};
use xynolog::types::Engine;
use xynolog_inference::client::{
    InferenceClient, InferenceResponse, StructuredResponse, TokenUsage,
};
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::factory::{InferenceDriver, create_inference_client};

use crate::cases;
use crate::catalogue::{answered_model, catalogue};
use crate::clock::{LONG, hurried, stepped};
use crate::hosted::{KEY, Provider, client};
use crate::stand_in::{Answer, Asks, StandIn, page, saying};

/// The headers HTTP itself needs, as this implementation's client sends
/// them.
const OF_HTTP: [&str; 3] = ["accept", "content-length", "host"];

/// What the table says is so of every request of `P`.
fn stated<P: Provider>() -> InferenceDriverCasesProvidersValue {
    let mut providers = cases().providers.into_iter();
    let found = providers.find(|(named, _)| crate::named(*named) == P::PROVIDER);
    found.expect("the table says what is so of it").1
}

/// Holds that every request `played` was sent carries its key as the table
/// states, what its body is where it has one, and nothing else.
fn each_carries_what_it_states<P: Provider>(played: &StandIn<P>) {
    let stated = stated::<P>();
    let key = stated.key_value.replace("{key}", KEY);
    for asked in played.asked() {
        assert_eq!(
            asked.header(&stated.key_header),
            Some(&*key),
            "{}",
            asked.what
        );
        let body = (!asked.body.is_empty()).then_some("application/json");
        assert_eq!(asked.header("content-type"), body, "{}", asked.what);
        for name in asked.headers.keys() {
            assert!(
                OF_HTTP.contains(&name.as_str())
                    || name == "content-type"
                    || *name == *stated.key_header,
                "{}: {name}",
                asked.what
            );
        }
    }
}

/// What a case is answered with, however often it is asked: what it states,
/// and no answer at all where it states no status.
fn answer(status: Option<i64>, said: Option<&Value>, text: Option<&str>) -> Answer {
    let Some(status) = status else {
        return Answer::HungUp;
    };
    let status = u16::try_from(status).expect("a status");
    match (said, text) {
        (Some(said), None) => saying(status, said),
        (None, Some(text)) => page(status, text),
        _ => panic!("an answer states its JSON or its text"),
    }
}

/// Holds that `failed` is `failure`, in the words `says`.
fn fails_as(
    name: &str,
    failure: &InferenceDriverCasesFailure,
    failed: &InferenceError,
    says: &str,
) {
    let (raised, status, stop_reason) = match failed {
        InferenceError::ProviderStatus(refused) => {
            (Some("ProviderStatusError"), Some(refused.status), None)
        }
        InferenceError::ProviderWithheld(_) => (Some("ProviderWithheldError"), None, None),
        InferenceError::StructuredRead(unread) => {
            let stop_reason = Some(&*unread.stop_reason);
            (Some("StructuredReadError"), None, stop_reason)
        }
        InferenceError::StructuredUnsupported(_) => {
            (Some("StructuredUnsupportedError"), None, None)
        }
        InferenceError::LimitsUnstated(_)
        | InferenceError::ProviderFailed(_)
        | InferenceError::ProviderUnanswered(_) => (None, None, None),
        other => panic!("{name}: the table states no failure of this kind: {other:?}"),
    };
    assert_eq!(
        (
            raised,
            status.map(i64::from),
            stop_reason,
            &*failed.to_string()
        ),
        (
            failure.raises.as_deref(),
            failure.status,
            failure.stop_reason.as_deref(),
            says
        ),
        "{name}"
    );
}

/// What is so of the client the factory makes, of each request, and of how
/// long the one that learns limits waits for its answer.
pub async fn is_as_stated<P: Provider>() {
    let stated = stated::<P>();
    let played = StandIn::<P>::stood_in().await;
    let client = client::<P>(P::MODEL, &played.origin);
    assert_eq!(client.provider(), P::PROVIDER);
    assert_eq!(client.model_id(), P::MODEL);
    assert_eq!(
        client.max_concurrency(),
        usize::try_from(stated.at_once).expect("a count")
    );
    assert_eq!(client.verify_detection_yield(), stated.checks_yield);

    let Some(seconds) = stated.limits_seconds else {
        return;
    };
    let bound = Duration::from_secs(seconds.try_into().expect("a wait"));
    played.set_model(Answer::Held);
    let asked = Instant::now();
    let step = || {
        // It is asked three times: a driver with no bound would be waited for without end.
        assert!(asked.elapsed() < bound * 4, "it waits past its bound");
        LONG
    };
    let ended = stepped(step, client.limits()).await;
    assert!(
        matches!(ended, Err(InferenceError::ProviderUnanswered(_))),
        "{ended:?}"
    );
    let arrived: Vec<_> = played
        .asked_for(Asks::Model)
        .iter()
        .map(|asked| asked.at)
        .collect();
    assert_eq!(arrived.len(), 3);
    for pair in arrived.windows(2) {
        let waited = pair[1] - pair[0];
        // What is waited before the request is asked again comes after it, and a few steps of the clock.
        assert!(
            (bound..bound + Duration::from_secs(5)).contains(&waited),
            "{waited:?}"
        );
    }
    each_carries_what_it_states(&played);
}

pub fn is_not_made<P: Provider>(case: &InferenceDriverCasesUnmadeItem) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let engine = Engine {
        provider: P::PROVIDER,
        model: case.model.clone(),
    };
    let refusal = create_inference_client(&engine, "http://127.0.0.1:1", Some(KEY), catalogue())
        .err()
        .unwrap_or_else(|| panic!("{}: a client is made", case.name));
    assert_eq!(refusal.to_string(), case.failure.says, "{}", case.name);
}

pub async fn learns<P: Provider>(case: &InferenceDriverCasesLimitsItem) {
    let name = &case.name;
    let played = StandIn::<P>::stood_in().await;
    played.set_model(answer(
        case.status,
        case.answer.as_ref(),
        case.answer_text.as_deref(),
    ));
    let client = client::<P>(&case.model, &played.origin);
    let learned = hurried(LONG, client.limits()).await;
    match (&case.failure, learned) {
        (None, Ok(learned)) => {
            assert_eq!(Some(json!(learned.wire)), case.limits, "{name}");
            assert_eq!(learned.output_tokens_per_hour, None, "{name}");
        }
        (Some(failure), Err(failed)) => fails_as(name, failure, &failed, &failure.says),
        (failure, learned) => panic!("{name}: {learned:?}, where it fails as {failure:?}"),
    }
    assert_eq!(played.whats(), case.asked, "{name}");
    each_carries_what_it_states(&played);
}

/// The element an array is asked of, as the service that asks for it states
/// it.
fn element_of(elements: &InferenceDriverCasesElements) -> Map<String, Value> {
    let formats: Vec<(String, Value)> = match elements.service {
        InferenceDriverCasesService::Worker => {
            let table = worker_answer_formats().expect("the Worker's formats");
            table
                .formats
                .into_iter()
                .map(|each| (each.name, each.element))
                .collect()
        }
        InferenceDriverCasesService::Librarian => {
            let table = librarian_answer_formats().expect("the Librarian's formats");
            table
                .formats
                .into_iter()
                .map(|each| (each.name, each.element))
                .collect()
        }
    };
    let found = formats
        .into_iter()
        .find(|(name, _)| *name == elements.format);
    match found {
        Some((_, Value::Object(element))) => element,
        other => panic!("{}: no element's schema: {other:?}", elements.format),
    }
}

pub async fn posts<P: Provider>(case: &InferenceDriverCasesRequestsItem) {
    let name = &case.name;
    let played = StandIn::<P>::stood_in().await;
    // Whatever is made of the answer, the request was made: this one refuses it, which no driver asks again for.
    if case.failure.is_none() {
        played.script([StandIn::<P>::told(400, "no", &[])]);
    }
    let client = client::<P>(&case.model, &played.origin);
    if case.elements.is_some() {
        // Whether an array can be asked of the model is known of the catalogue, and in the words an array fails in.
        match (&case.failure, client.holds_to_a_schema().await) {
            (None, held) => held.unwrap_or_else(|failed| panic!("{name}: {failed:?}")),
            (Some(failure), held) => {
                fails_as(name, failure, &held.expect_err(name), &failure.says);
            }
        }
        assert!(played.asked().is_empty(), "{name}: {:?}", played.whats());
    }
    let max_tokens = case.max_tokens.try_into().expect("a length");
    let ended = match &case.elements {
        None => client
            .generate_text(&case.prompt, max_tokens, case.temperature)
            .await
            .map(drop),
        Some(elements) => client
            .generate_structured(
                &case.prompt,
                max_tokens,
                case.temperature,
                &element_of(elements),
            )
            .await
            .map(drop),
    };
    let failed = ended.expect_err("no answer is scripted");
    if let Some(failure) = &case.failure {
        fails_as(name, failure, &failed, &failure.says);
        assert!(played.asked().is_empty(), "{name}: {:?}", played.whats());
        return;
    }
    assert!(
        matches!(failed, InferenceError::ProviderStatus(_)),
        "{name}: {failed:?}"
    );
    let path = case.path.as_deref().expect("a path");
    assert_eq!(played.whats(), [format!("POST {path}")], "{name}");
    let posted = played.generations();
    assert_eq!(posted, [json!(case.body)], "{name}");
    // Google has a generation's settings in a member of their own, and the others beside the prompt.
    let settings = posted[0].get("generationConfig").unwrap_or(&posted[0]);
    assert_eq!(
        client.sends_temperature(),
        settings.get("temperature").is_some(),
        "{name}"
    );
    each_carries_what_it_states(&played);
}

/// What a generation of `case` is read as, or why it is not.
async fn read<P: Provider>(
    case: &InferenceDriverCasesAnswersItem,
    client: &InferenceDriver,
) -> Result<
    (
        Option<String>,
        Option<Vec<Value>>,
        String,
        Option<TokenUsage>,
    ),
    InferenceError,
> {
    if !case.structured {
        let InferenceResponse {
            text,
            stop_reason,
            usage,
        } = client.generate_text("p", 100, 0.2).await?;
        return Ok((Some(text), None, stop_reason, usage));
    }
    // Two of its properties are optional. A provider that takes no optional property is sent each as one that takes null.
    let loose = json!({
        "type": "object",
        "properties": {
            "exact": {"type": "string"},
            "prefix": {"type": "string"},
            "suffix": {"type": "string"},
        },
        "required": ["exact"],
        "additionalProperties": false,
    });
    let loose = loose.as_object().expect("a schema");
    let StructuredResponse {
        items,
        stop_reason,
        usage,
    } = client.generate_structured("p", 100, 0.2, loose).await?;
    Ok((None, Some(items), stop_reason, usage))
}

pub async fn reads<P: Provider>(case: &InferenceDriverCasesAnswersItem) {
    let name = &case.name;
    let model = answered_model(case);
    let played = StandIn::<P>::stood_in().await;
    let said = answer(
        case.status,
        case.answer.as_ref(),
        case.answer_text.as_deref(),
    );
    played.script([said.clone(), said.clone(), said]);
    let client = client::<P>(&model, &played.origin);
    let ended = hurried(LONG, read::<P>(case, &client)).await;
    match (&case.failure, ended) {
        (None, Ok(ended)) => {
            let tokens = case.input_tokens.zip(case.output_tokens);
            let usage = tokens.map(|(input, output)| TokenUsage {
                input_tokens: input.try_into().expect("a count"),
                output_tokens: output.try_into().expect("a count"),
            });
            let elements = case
                .elements
                .as_ref()
                .map(|all| all.iter().map(|each| json!(each)).collect());
            let stop_reason = case.stop_reason.clone().expect("why it stopped");
            assert_eq!(
                ended,
                (case.text.clone(), elements, stop_reason, usage),
                "{name}"
            );
        }
        (Some(failure), Err(failed)) => {
            fails_as(
                name,
                failure,
                &failed,
                &failure.says.replace(&case.model, &model),
            );
        }
        (failure, ended) => panic!("{name}: {ended:?}, where it fails as {failure:?}"),
    }
    each_carries_what_it_states(&played);
}
