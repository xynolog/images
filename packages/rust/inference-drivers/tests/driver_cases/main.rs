//! Protocol's `inference/driver-cases`, run against every driver this build
//! makes, each asking a stand-in for its provider: when a request is asked
//! again, how long is waited first and what it fails with (WORKER-SERVICE.md
//! F10, F11), and the outcome each generation is counted with (T3). Of a
//! provider a model catalogue tells of, also what is so of its every
//! request, the model no client is made for, how a model's limits are
//! learned, the request a generation posts, and what is made of an answer;
//! and what is so of each such provider that the table does not state.
//!
//! Whether a provider has a driver is asked of the factory, so one that
//! gains a driver fails here until its cases are run.

#[cfg(feature = "catalogued")]
mod alike;
#[cfg(feature = "catalogued")]
mod answers;
#[cfg(feature = "anthropic")]
mod anthropic;
#[cfg(feature = "hosted")]
mod catalogue;
#[cfg(feature = "catalogued")]
mod catalogued;
#[cfg(feature = "google")]
mod google;
#[cfg(feature = "hosted")]
mod hosted;
#[cfg(feature = "catalogued")]
mod limits;
#[cfg(feature = "ollama")]
mod ollama;
#[cfg(feature = "openai")]
mod openai;
#[cfg(feature = "together")]
mod together;

#[cfg(feature = "requests")]
#[allow(dead_code)]
#[path = "../support/clock.rs"]
mod clock;
#[cfg(feature = "hosted")]
#[allow(dead_code)]
#[path = "../support/stand_in.rs"]
mod stand_in;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use opentelemetry::{KeyValue, global};
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use serde_json::json;
use xynolog::protocol_data::{
    InferenceDriverCases, InferenceDriverCasesCountedItem, InferenceDriverCasesInferenceProvider,
    InferenceDriverCasesModelsValue, inference_driver_cases,
};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_details_no_elements,
    worker_messages_details_not_an_object, worker_messages_details_not_array,
    worker_messages_details_not_json, worker_messages_details_several,
    worker_messages_errors_unreadable,
};
use xynolog::types::{Engine, InferenceProvider};
use xynolog_inference::error::InferenceError;
use xynolog_inference_drivers::factory::{FactoryError, create_inference_client};

#[cfg(feature = "ollama")]
use clock::soon;

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

fn cases() -> InferenceDriverCases {
    inference_driver_cases(&protocol()).expect("the driver cases are read as their type")
}

/// The provider a case names, as an engine names it.
fn named(provider: InferenceDriverCasesInferenceProvider) -> InferenceProvider {
    serde_json::from_value(json!(provider)).expect("the table's providers are the protocol's")
}

/// Whether this build has a driver of `provider`.
fn driven(provider: InferenceProvider) -> bool {
    // What a binary that links a driver installs at its start.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let engine = Engine {
        provider,
        model: "m".to_owned(),
    };
    match create_inference_client(
        &engine,
        "http://127.0.0.1:1",
        Some("k"),
        Path::new("/no/such/catalogue.json"),
    ) {
        Ok(_) | Err(FactoryError::CatalogueRequired { .. }) => true,
        Err(FactoryError::NotMade(_) | FactoryError::FeatureOff(_)) => false,
        Err(refusal) => panic!("{provider:?} has a driver, and no client of it: {refusal}"),
    }
}

/// Holds that `provider`, which is not played here, has no driver that
/// `case` would be run against.
fn is_undriven(provider: InferenceProvider, case: &str) {
    assert!(
        !driven(provider),
        "{provider:?} has a driver, and this is not run against it: {case}"
    );
}

/// `$run`, with `$P` the API of `$provider`, one a model catalogue tells of,
/// as it is played here. One that is not played has no driver.
macro_rules! played_on {
    ($provider:expr, $case:expr, $P:ident => $run:expr) => {
        match $provider {
            #[cfg(feature = "google")]
            InferenceProvider::Google => {
                type $P = $crate::google::GoogleApi;
                $run
            }
            #[cfg(feature = "openai")]
            InferenceProvider::Openai => {
                type $P = $crate::openai::OpenAiApi;
                $run
            }
            #[cfg(feature = "together")]
            InferenceProvider::Together => {
                type $P = $crate::together::TogetherApi;
                $run
            }
            unplayed => $crate::is_undriven(unplayed, $case),
        }
    };
}

#[cfg(feature = "catalogued")]
use played_on;

/// What the model catalogue says of a model the cases ask.
fn facts_of(model: &str) -> InferenceDriverCasesModelsValue {
    cases()
        .models
        .remove(model)
        .unwrap_or_else(|| panic!("the table states no model {model}"))
}

/// The provider of a model the cases ask.
fn provider_of(model: &str) -> InferenceProvider {
    named(facts_of(model).provider)
}

#[test]
fn each_section_of_the_table_states_a_case_and_is_run_here() {
    // Each by its name: one the table gains does not compile until it is run.
    let InferenceDriverCases {
        _comment,
        providers,
        models,
        unmade,
        limits,
        requests,
        answers,
        askings,
        counted,
    } = cases();
    for (section, stated) in [
        ("providers", providers.len()),
        ("models", models.len()),
        ("unmade", unmade.len()),
        ("limits", limits.len()),
        ("requests", requests.len()),
        ("answers", answers.len()),
        ("askings", askings.len()),
        ("counted", counted.len()),
    ] {
        assert!(stated > 0, "{section} states no case: nothing is read");
    }
    // Those that name a provider are run with that provider's own.
    for case in askings {
        let Some(provider) = case.provider.map(named) else {
            continue;
        };
        played_on!(provider, &case.name, P => {
            assert_eq!(<P as hosted::Provider>::PROVIDER, provider);
        });
    }
}

#[tokio::test(start_paused = true)]
async fn each_client_and_each_request_is_as_the_table_says_of_its_provider() {
    for provider in cases().providers.into_keys().map(named) {
        played_on!(provider, "what is so of it", P => catalogued::is_as_stated::<P>().await);
    }
}

#[test]
fn no_client_is_made_of_a_model_that_cannot_be_asked_as_each_case_says() {
    for case in cases().unmade {
        played_on!(provider_of(&case.model), &case.name, P => catalogued::is_not_made::<P>(&case));
    }
}

#[tokio::test]
async fn a_generation_posts_the_request_each_case_says() {
    for case in cases().requests {
        played_on!(provider_of(&case.model), &case.name, P => catalogued::posts::<P>(&case).await);
    }
}

/// What the model of `case` is called: one no other case asks, so that what
/// is counted of it is the case's.
fn counted_model(case: &str) -> String {
    format!("counted-{case}")
}

/// What was counted of each model, by its provider and its name: each value
/// of one attribute, and how many.
type Counted = BTreeMap<(String, String), BTreeMap<String, u64>>;

/// What every generation of this program is counted to.
struct Counting {
    exporter: InMemoryMetricExporter,
    provider: SdkMeterProvider,
}

/// The one there is: what a process counts to is the whole process's.
fn counting() -> &'static Counting {
    static COUNTING: OnceLock<Counting> = OnceLock::new();
    COUNTING.get_or_init(|| {
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(exporter.clone()).build())
            .build();
        global::set_meter_provider(provider.clone());
        Counting { exporter, provider }
    })
}

/// The counter of generations, and the attribute that says how each ended.
const CALLS: [&str; 2] = ["xynolog.inference.calls", "inference.outcome"];

impl Counting {
    /// What `counter` holds of each model whose name begins with `named`, by
    /// the values of its attribute `by`.
    fn held(&self, [counter, by]: [&str; 2], named: &str) -> Counted {
        self.provider
            .force_flush()
            .expect("the metrics are exported");
        let exports = self.exporter.get_finished_metrics().expect("the metrics");
        let metrics = exports
            .last()
            .into_iter()
            .flat_map(|export| export.scope_metrics())
            .flat_map(|scope| scope.metrics())
            .filter(|metric| metric.name() == counter);
        let mut held = Counted::new();
        for metric in metrics {
            let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric.data() else {
                panic!("{counter} is no counter: {:?}", metric.data());
            };
            for point in sum.data_points() {
                let stated = |key: &str| {
                    let mut each = point.attributes();
                    let found: Option<&KeyValue> = each.find(|each| each.key.as_str() == key);
                    found.expect(key).value.as_str().into_owned()
                };
                let model = stated("inference.model");
                if model.starts_with(named) {
                    *held
                        .entry((stated("inference.provider"), model))
                        .or_default()
                        .entry(stated(by))
                        .or_default() += point.value();
                }
            }
        }
        held
    }
}

/// How the generation of `case` ended, of a `provider` that is played here.
/// One that is not has no driver.
async fn ended(
    provider: InferenceProvider,
    case: &InferenceDriverCasesCountedItem,
) -> Option<Result<(), InferenceError>> {
    match provider {
        #[cfg(feature = "anthropic")]
        InferenceProvider::Anthropic => {
            Some(hosted::counted::<anthropic::AnthropicApi>(case).await)
        }
        #[cfg(feature = "google")]
        InferenceProvider::Google => Some(hosted::counted::<google::GoogleApi>(case).await),
        #[cfg(feature = "ollama")]
        InferenceProvider::Ollama => Some(ollama::counted(case).await),
        #[cfg(feature = "openai")]
        InferenceProvider::Openai => Some(hosted::counted::<openai::OpenAiApi>(case).await),
        #[cfg(feature = "together")]
        InferenceProvider::Together => Some(hosted::counted::<together::TogetherApi>(case).await),
        unplayed => {
            is_undriven(unplayed, &case.name);
            None
        }
    }
}

/// Holds that a generation `ended` as `case` states: answered, or failed
/// by the row it names.
fn as_stated(case: &InferenceDriverCasesCountedItem, ended: Result<(), InferenceError>) {
    let name = &case.name;
    let failure = match (case.fails.as_deref(), ended) {
        (None, Ok(())) => return,
        (Some(_), Err(failure)) => failure,
        (fails, ended) => panic!("{name}: {ended:?}, where the case fails by {fails:?}"),
    };
    match (case.fails.as_deref().expect("a row"), &failure) {
        ("unreadable", InferenceError::StructuredRead(unread)) => {
            let detail = match case.detail.as_deref() {
                Some("empty") => worker_messages_details_empty(),
                Some("not-an-object") => worker_messages_details_not_an_object(),
                Some("not-json") => worker_messages_details_not_json(),
                // What the stand-ins answer in the place of an array.
                Some("not-array") => worker_messages_details_not_array("object"),
                Some("several") => worker_messages_details_several("2"),
                Some("no-elements") => worker_messages_details_no_elements(),
                other => panic!("{name}: nothing here is unreadable as {other:?}"),
            };
            assert_eq!(
                unread.to_string(),
                worker_messages_errors_unreadable(&detail, &unread.stop_reason),
                "{name}"
            );
        }
        ("refused" | "wait-stated", InferenceError::ProviderStatus(_))
        | ("withheld", InferenceError::ProviderWithheld(_))
        | ("generation-unanswered", InferenceError::ProviderUnanswered(_))
        | ("generation-failed", InferenceError::ProviderFailed(_))
        | (
            "no-structured-outputs" | "catalogue-no-structured-outputs",
            InferenceError::StructuredUnsupported(_),
        ) => {}
        (row, failure) => panic!("{name}: {failure:?}, where the case fails by {row}"),
    }
}

#[tokio::test]
async fn each_generation_is_counted_once_with_the_outcome_its_case_states() {
    let counting = counting();
    let mut stated = Counted::new();
    for case in cases().counted {
        for each in &case.providers {
            let Some(ended) = ended(named(*each), &case).await else {
                continue;
            };
            as_stated(&case, ended);
            if let Some(outcome) = &case.outcome {
                stated.insert(
                    (each.as_str().to_owned(), counted_model(&case.name)),
                    BTreeMap::from([(outcome.clone(), 1)]),
                );
            }
        }
    }
    assert_eq!(counting.held(CALLS, &counted_model("")), stated);
}
