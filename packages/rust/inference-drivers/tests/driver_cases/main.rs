//! Protocol's `inference/driver-cases`, run against every driver this build
//! makes, each asking a stand-in for its provider: when a request is asked
//! again, how long is waited first and what it fails with (WORKER-SERVICE.md
//! F10, F11), and the outcome each generation is counted with (T3).
//!
//! The table's other sections are of the providers a model catalogue tells
//! of, and this implementation has no driver of one. Whether a provider has
//! a driver is asked of the factory, so one that gains a driver fails here
//! until its cases are run.

#[cfg(feature = "anthropic")]
mod anthropic;
#[cfg(feature = "hosted")]
mod hosted;
#[cfg(feature = "ollama")]
mod ollama;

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

use opentelemetry::{KeyValue, global};
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use serde_json::json;
use xynolog::protocol_data::{
    InferenceDriverCases, InferenceDriverCasesCountedItem, InferenceDriverCasesInferenceProvider,
    inference_driver_cases,
};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_details_not_an_object,
    worker_messages_details_not_array, worker_messages_details_not_json,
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
        Ok(_) => true,
        Err(FactoryError::NotMade(_) | FactoryError::FeatureOff(_)) => false,
        Err(refusal) => panic!("{provider:?} has a driver, and no client of it: {refusal}"),
    }
}

#[test]
fn no_case_of_a_provider_that_has_a_driver_is_left_unrun() {
    // Each section by its name: one the table gains does not compile until it is run, or is of no driver here.
    let InferenceDriverCases {
        _comment,
        providers,
        models,
        unmade,
        limits,
        requests,
        answers,
        askings,
        counted: _,
    } = cases();
    let of = |model: &str| {
        let stated = models.get(model);
        stated
            .unwrap_or_else(|| panic!("the table states no model {model}"))
            .provider
    };
    let mut unrun = Vec::new();
    unrun.extend(providers.keys().map(|named| (*named, "what is so of it")));
    unrun.extend(unmade.iter().map(|case| (of(&case.model), &*case.name)));
    unrun.extend(limits.iter().map(|case| (of(&case.model), &*case.name)));
    unrun.extend(requests.iter().map(|case| (of(&case.model), &*case.name)));
    unrun.extend(answers.iter().map(|case| (of(&case.model), &*case.name)));
    // A case of every provider's is run below, and so is a case that counts.
    unrun.extend(
        askings
            .iter()
            .filter_map(|case| Some((case.provider?, &*case.name))),
    );
    assert!(
        !unrun.is_empty(),
        "the table states no case: this reads nothing"
    );
    for (provider, case) in unrun {
        assert!(
            !driven(named(provider)),
            "{} has a driver, and this is not run against it: {case}",
            provider.as_str()
        );
    }
}

/// What the model of `case` is called: one no other case asks, so that what
/// is counted of it is the case's.
fn counted_model(case: &str) -> String {
    format!("counted-{case}")
}

/// How many generations of each case's model, of each provider, were
/// counted with each outcome.
fn outcomes(
    exporter: &InMemoryMetricExporter,
) -> BTreeMap<(String, String), BTreeMap<String, u64>> {
    let mut outcomes: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
    let exports = exporter.get_finished_metrics().expect("the metrics");
    let calls = exports
        .last()
        .into_iter()
        .flat_map(|export| export.scope_metrics())
        .flat_map(|scope| scope.metrics())
        .filter(|metric| metric.name() == "xynolog.inference.calls");
    for metric in calls {
        let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric.data() else {
            panic!("the calls are no counter: {:?}", metric.data());
        };
        for point in sum.data_points() {
            let stated = |key: &str| {
                let mut each = point.attributes();
                let found: Option<&KeyValue> = each.find(|each| each.key.as_str() == key);
                found.expect(key).value.as_str().into_owned()
            };
            let model = stated("inference.model");
            if model.starts_with(&counted_model("")) {
                *outcomes
                    .entry((stated("inference.provider"), model))
                    .or_default()
                    .entry(stated("inference.outcome"))
                    .or_default() += point.value();
            }
        }
    }
    outcomes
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
        #[cfg(feature = "ollama")]
        InferenceProvider::Ollama => Some(ollama::counted(case).await),
        unplayed => {
            assert!(
                !driven(unplayed),
                "{unplayed:?} has a driver, and this is not run against it: {}",
                case.name
            );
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
        | ("no-structured-outputs", InferenceError::StructuredUnsupported(_)) => {}
        (row, failure) => panic!("{name}: {failure:?}, where the case fails by {row}"),
    }
}

#[tokio::test]
async fn each_generation_is_counted_once_with_the_outcome_its_case_states() {
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(exporter.clone()).build())
        .build();
    global::set_meter_provider(provider.clone());

    let mut stated: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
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
    provider.force_flush().expect("the metrics are exported");
    assert_eq!(outcomes(&exporter), stated);
}
