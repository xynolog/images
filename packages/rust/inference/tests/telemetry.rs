//! The counts of each generation, against the `xynolog.inference.*` rows of
//! Protocol's `service-telemetry/telemetry.json`, as Python's
//! `test_telemetry.py` holds its drivers' to them: what is recorded is what
//! the table lists, each generation is counted once by how it ended, the
//! tokens are the provider's, and every generation is timed in milliseconds.
//!
//! Here a generation is recorded as a driver records one, and nothing else:
//! that a driver records each of its generations so is the driver's own
//! tests' to hold.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use opentelemetry::global;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, Metric, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use xynolog::protocol_data::service_telemetry_telemetry;
use xynolog::types::{InferenceProvider, ServiceTelemetryTelemetryMetricsItemInstrument};
use xynolog_inference::telemetry::{Generation, Outcome};
use xynolog_inference::tokens::Counts;

const PREFIX: &str = "xynolog.inference.";

/// The process's metrics, exported to memory: the first call installs the
/// provider every count is taken from.
fn installed() -> &'static (SdkMeterProvider, InMemoryMetricExporter) {
    static INSTALLED: OnceLock<(SdkMeterProvider, InMemoryMetricExporter)> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(exporter.clone()).build())
            .build();
        global::set_meter_provider(provider.clone());
        (provider, exporter)
    })
}

/// How a metric was recorded.
#[derive(Debug)]
enum Instrument {
    Counter { monotonic: bool },
    Histogram,
}

/// A metric as it was exported.
#[derive(Debug)]
struct Recorded {
    instrument: Instrument,
    unit: String,
    description: String,
    points: Vec<Point>,
}

/// One point of a metric: its attributes, and what it holds.
#[derive(Debug)]
struct Point {
    attributes: BTreeMap<String, String>,
    /// A counter's value, or a histogram's count.
    count: u64,
    /// A histogram's sum.
    sum: Option<f64>,
}

fn attributes<'a>(
    each: impl Iterator<Item = &'a opentelemetry::KeyValue>,
) -> BTreeMap<String, String> {
    each.map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
        .collect()
}

fn recorded(metric: &Metric) -> Recorded {
    let (instrument, points) = match metric.data() {
        AggregatedMetrics::U64(MetricData::Sum(sum)) => (
            Instrument::Counter {
                monotonic: sum.is_monotonic(),
            },
            sum.data_points()
                .map(|point| Point {
                    attributes: attributes(point.attributes()),
                    count: point.value(),
                    sum: None,
                })
                .collect(),
        ),
        AggregatedMetrics::F64(MetricData::Histogram(histogram)) => (
            Instrument::Histogram,
            histogram
                .data_points()
                .map(|point| Point {
                    attributes: attributes(point.attributes()),
                    count: point.count(),
                    sum: Some(point.sum()),
                })
                .collect(),
        ),
        other => panic!(
            "{} is neither a counter nor a histogram: {other:?}",
            metric.name()
        ),
    };
    Recorded {
        instrument,
        unit: metric.unit().to_owned(),
        description: metric.description().to_owned(),
        points,
    }
}

/// The metrics exported now under the SDK's scope, by name.
fn exported() -> BTreeMap<String, Recorded> {
    let (provider, exporter) = installed();
    provider.force_flush().expect("the metrics are exported");
    let exports = exporter
        .get_finished_metrics()
        .expect("what was exported is read");
    let now = exports.last().expect("a flush exports");
    now.scope_metrics()
        .filter(|scope| scope.scope().name() == xynolog::telemetry::SCOPE)
        .flat_map(|scope| scope.metrics())
        .map(|metric| (metric.name().to_owned(), recorded(metric)))
        .collect()
}

/// The points of `recorded` that a test's model made.
fn made_by(model: &str, recorded: Recorded) -> Vec<Point> {
    recorded
        .points
        .into_iter()
        .filter(|point| point.attributes.get("inference.model").map(String::as_str) == Some(model))
        .collect()
}

/// The points of the metric `name` that a test's model made.
fn of(model: &str, name: &str) -> Vec<Point> {
    exported()
        .remove(name)
        .map(|recorded| made_by(model, recorded))
        .unwrap_or_default()
}

/// What the points of `name` a test's model made hold, by the value of
/// `key`.
fn by(model: &str, name: &str, key: &str) -> BTreeMap<String, u64> {
    of(model, name)
        .into_iter()
        .map(|point| (point.attributes[key].clone(), point.count))
        .collect()
}

fn counted(input: u64, output: u64) -> Counts {
    Counts {
        input: Some(input),
        output: Some(output),
    }
}

#[test]
fn what_is_recorded_is_what_the_table_lists() {
    const MODEL: &str = "the-table's-model";
    installed();
    Generation::begun(InferenceProvider::Ollama, MODEL).ended(Outcome::Success, counted(412, 57));
    Generation::begun(InferenceProvider::Anthropic, MODEL).ended(Outcome::Error, Counts::default());
    Generation::begun(InferenceProvider::Anthropic, MODEL).ended(Outcome::Success, counted(10, 5));

    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let listed: BTreeMap<String, _> = service_telemetry_telemetry(&protocol)
        .expect("the telemetry table is read as its type")
        .metrics
        .into_iter()
        .filter(|row| row.name.starts_with(PREFIX))
        .map(|row| (row.name.clone(), row))
        .collect();
    assert!(
        !listed.is_empty(),
        "the table lists no inference metric: this gate reads nothing"
    );
    let mut exported = exported();
    let recorded: BTreeSet<String> = exported
        .keys()
        .filter(|name| name.starts_with(PREFIX))
        .cloned()
        .collect();
    assert_eq!(recorded, listed.keys().cloned().collect());

    for (name, row) in &listed {
        let metric = exported
            .remove(name)
            .expect("each listed metric was recorded");
        match (&row.instrument, &metric.instrument) {
            (
                ServiceTelemetryTelemetryMetricsItemInstrument::Counter,
                Instrument::Counter { monotonic },
            ) => assert!(monotonic, "{name} is not a counter"),
            (ServiceTelemetryTelemetryMetricsItemInstrument::Histogram, Instrument::Histogram) => {}
            (listed, recorded) => {
                panic!("{name} is listed as a {listed:?}, and recorded as {recorded:?}")
            }
        }
        assert_eq!(
            metric.unit,
            row.unit.as_ref().map_or("", |unit| unit.as_str()),
            "{name}"
        );
        // The table states no description of a metric: one set here would restate nothing it states.
        assert_eq!(metric.description, "", "{name}");
        let keys: BTreeSet<&str> = row
            .attributes
            .iter()
            .map(|attribute| attribute.key.as_str())
            .collect();
        let ours = made_by(MODEL, metric);
        assert!(!ours.is_empty(), "no {name} was recorded");
        for point in &ours {
            let carried: BTreeSet<&str> = point.attributes.keys().map(String::as_str).collect();
            assert_eq!(carried, keys, "{name}");
        }
        for attribute in &row.attributes {
            let Some(values) = &attribute.values else {
                continue;
            };
            let values: BTreeSet<String> = values
                .iter()
                .map(|value| {
                    serde_json::to_value(value)
                        .expect("a listed value is JSON")
                        .as_str()
                        .expect("an inference attribute's values are text")
                        .to_owned()
                })
                .collect();
            let seen: BTreeSet<String> = ours
                .iter()
                .map(|point| point.attributes[&attribute.key].clone())
                .collect();
            if attribute.key == "inference.provider" {
                // The table lists every provider the protocol names, and this traffic is two of them.
                assert_eq!(
                    seen,
                    BTreeSet::from(["anthropic".to_owned(), "ollama".to_owned()]),
                    "{name}"
                );
                assert!(seen.is_subset(&values), "{name}: {seen:?} of {values:?}");
            } else {
                assert_eq!(seen, values, "{name}: {}", attribute.key);
            }
        }
    }
}

#[test]
fn a_generation_is_counted_once_by_how_it_ended_and_its_tokens_are_the_providers() {
    const MODEL: &str = "counted-model";
    installed();
    Generation::begun(InferenceProvider::Ollama, MODEL).ended(Outcome::Success, counted(412, 57));
    Generation::begun(InferenceProvider::Ollama, MODEL).ended(Outcome::Success, counted(3, 9));
    // What the provider did not count adds nothing, and a count of none adds nothing either.
    Generation::begun(InferenceProvider::Ollama, MODEL).ended(
        Outcome::Success,
        Counts {
            input: Some(7),
            output: None,
        },
    );
    Generation::begun(InferenceProvider::Ollama, MODEL).ended(Outcome::Error, counted(0, 0));
    Generation::begun(InferenceProvider::Ollama, MODEL).ended(Outcome::Error, Counts::default());

    assert_eq!(
        by(MODEL, "xynolog.inference.calls", "inference.outcome"),
        BTreeMap::from([("success".to_owned(), 3), ("error".to_owned(), 2)])
    );
    assert_eq!(
        by(MODEL, "xynolog.inference.tokens", "inference.direction"),
        BTreeMap::from([
            ("input".to_owned(), 412 + 3 + 7),
            ("output".to_owned(), 57 + 9)
        ])
    );
    // Every generation is timed, the failing ones too.
    assert_eq!(
        by(MODEL, "xynolog.inference.duration", "inference.outcome"),
        by(MODEL, "xynolog.inference.calls", "inference.outcome")
    );
}

#[tokio::test(start_paused = true)]
async fn a_generation_is_timed_in_milliseconds_from_its_beginning_to_its_end() {
    const MODEL: &str = "timed-model";
    installed();
    let generation = Generation::begun(InferenceProvider::Ollama, MODEL);
    tokio::time::advance(Duration::from_millis(250)).await;
    generation.ended(Outcome::Success, Counts::default());

    let timed = of(MODEL, "xynolog.inference.duration");
    assert_eq!(timed.len(), 1, "{timed:?}");
    assert_eq!((timed[0].count, timed[0].sum), (1, Some(250.0)));
}

#[test]
fn a_generation_dropped_before_it_ended_is_an_error_that_cost_nothing_counted() {
    const MODEL: &str = "dropped-model";
    installed();
    drop(Generation::begun(InferenceProvider::Ollama, MODEL));

    assert_eq!(
        by(MODEL, "xynolog.inference.calls", "inference.outcome"),
        BTreeMap::from([("error".to_owned(), 1)])
    );
    assert_eq!(
        by(MODEL, "xynolog.inference.duration", "inference.outcome"),
        BTreeMap::from([("error".to_owned(), 1)])
    );
    assert!(by(MODEL, "xynolog.inference.tokens", "inference.direction").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_generation_its_caller_cancelled_is_counted_as_an_error() {
    const MODEL: &str = "cancelled-model";
    installed();
    let generating = async {
        let generation = Generation::begun(InferenceProvider::Anthropic, MODEL);
        std::future::pending::<()>().await;
        generation.ended(Outcome::Success, counted(1, 1));
    };
    assert!(
        tokio::time::timeout(Duration::from_secs(1), generating)
            .await
            .is_err()
    );

    assert_eq!(
        by(MODEL, "xynolog.inference.calls", "inference.outcome"),
        BTreeMap::from([("error".to_owned(), 1)])
    );
    assert!(by(MODEL, "xynolog.inference.tokens", "inference.direction").is_empty());
}
