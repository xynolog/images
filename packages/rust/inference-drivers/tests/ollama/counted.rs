//! What the driver counts of its generations, against the
//! `xynolog.inference.*` rows of Protocol's
//! `service-telemetry/telemetry.json` (`test_telemetry.py`).

use std::collections::{BTreeMap, BTreeSet};

use opentelemetry::{KeyValue, global};
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, Metric, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use serde_json::{Value, json};
use xynolog::protocol_data::service_telemetry_telemetry;
use xynolog::types::ServiceTelemetryTelemetryMetricsItemInstrument as Instrument;
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::ollama::OllamaInferenceClient;

use crate::played::{Answer, GENERATE, Ollama, generated, refused};
use crate::{protocol, soon};

const PREFIX: &str = "xynolog.inference.";

/// A model no other test asks, so what is counted of it is this test's.
const COUNTED: &str = "telemetry-llama";

/// What a metric holds of `COUNTED`: each point's attributes, and a
/// counter's value or a histogram's count.
struct Recorded {
    instrument: Instrument,
    points: Vec<(BTreeMap<String, String>, u64)>,
}

impl Recorded {
    fn of(metric: &Metric) -> Recorded {
        let (instrument, points) = match metric.data() {
            AggregatedMetrics::U64(MetricData::Sum(sum)) if sum.is_monotonic() => (
                Instrument::Counter,
                sum.data_points()
                    .map(|point| (stated(point.attributes()), point.value()))
                    .collect::<Vec<_>>(),
            ),
            AggregatedMetrics::F64(MetricData::Histogram(histogram)) => (
                Instrument::Histogram,
                histogram
                    .data_points()
                    .map(|point| (stated(point.attributes()), point.count()))
                    .collect(),
            ),
            other => panic!("{} is no instrument a row lists: {other:?}", metric.name()),
        };
        Recorded {
            instrument,
            points: points
                .into_iter()
                .filter(|(attributes, _)| attributes["inference.model"] == COUNTED)
                .collect(),
        }
    }

    /// What the points hold, by the value of their attribute `key`.
    fn by(&self, key: &str) -> BTreeMap<&str, u64> {
        self.points
            .iter()
            .map(|(attributes, count)| (attributes[key].as_str(), *count))
            .collect()
    }
}

fn stated<'a>(attributes: impl Iterator<Item = &'a KeyValue>) -> BTreeMap<String, String> {
    attributes
        .map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
        .collect()
}

/// Generations that end each way the rows list.
async fn traffic() {
    let ollama = Ollama::scripted([
        generated(
            "hello",
            &json!({"prompt_eval_count": 412, "eval_count": 57}),
        ),
        // Its provider reports no tokens: it is counted as a call, and adds none.
        generated("hello", &json!({})),
        refused(500, "busy"),
        // Empty, and still counted by the provider: the tokens were spent.
        generated("", &json!({"prompt_eval_count": 3, "eval_count": 9})),
        Answer::Held,
    ])
    .await;
    let client = OllamaInferenceClient::new(COUNTED, &ollama.origin).expect("a client");
    client.generate_text("p", 100, 0.0).await.expect("a text");
    client.generate_text("p", 100, 0.0).await.expect("a text");
    for _ in 0..2 {
        client.generate_text("p", 100, 0.0).await.expect_err("none");
    }
    // What is refused before it is asked is no generation.
    client
        .generate_text("p", 8192, 0.0)
        .await
        .expect_err("over the window");
    // A generation its caller cancelled ended, and not well.
    let cancelled = tokio::spawn(async move { client.generate_text("p", 100, 0.0).await });
    ollama.arrived(GENERATE, 5).await;
    cancelled.abort();
    soon(cancelled).await.expect_err("it was cancelled");
}

#[tokio::test]
async fn each_generation_is_counted_once_as_the_table_lists_by_how_it_ended_with_its_providers_tokens()
 {
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(exporter.clone()).build())
        .build();
    global::set_meter_provider(provider.clone());
    traffic().await;
    provider.force_flush().expect("the metrics are exported");
    let exports = exporter.get_finished_metrics().expect("the metrics");
    let recorded: BTreeMap<String, Recorded> = exports
        .last()
        .expect("a flush exports")
        .scope_metrics()
        .flat_map(|scope| scope.metrics())
        .filter(|metric| metric.name().starts_with(PREFIX))
        .map(|metric| (metric.name().to_owned(), Recorded::of(metric)))
        .collect();

    let rows: Vec<_> = service_telemetry_telemetry(&protocol())
        .expect("the telemetry table")
        .metrics
        .into_iter()
        .filter(|row| row.name.starts_with(PREFIX))
        .collect();
    let listed: BTreeSet<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert!(!listed.is_empty(), "the table lists no inference metric");
    assert_eq!(
        recorded.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        listed
    );
    for row in &rows {
        let metric = &recorded[&row.name];
        assert_eq!(metric.instrument, row.instrument, "{}", row.name);
        let keys: BTreeSet<&str> = row
            .attributes
            .iter()
            .map(|each| each.key.as_str())
            .collect();
        assert!(!metric.points.is_empty(), "no {} was recorded", row.name);
        for (attributes, _) in &metric.points {
            let carried: BTreeSet<&str> = attributes.keys().map(String::as_str).collect();
            assert_eq!(carried, keys, "{}", row.name);
        }
        for attribute in &row.attributes {
            let Some(values) = &attribute.values else {
                continue;
            };
            let values = serde_json::to_value(values).expect("the values");
            let values: BTreeSet<&str> = values
                .as_array()
                .expect("a list")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let seen: BTreeSet<&str> = metric.by(&attribute.key).into_keys().collect();
            if attribute.key == "inference.provider" {
                // The table lists every provider the protocol names, and this traffic is one's.
                assert_eq!(seen, BTreeSet::from(["ollama"]), "{}", row.name);
                assert!(seen.is_subset(&values), "{}", row.name);
            } else {
                assert_eq!(seen, values, "{}: {}", row.name, attribute.key);
            }
        }
    }

    let outcomes = BTreeMap::from([("success", 2), ("error", 3)]);
    let by = |metric: &str, key: &str| recorded[&format!("{PREFIX}{metric}")].by(key);
    assert_eq!(by("calls", "inference.outcome"), outcomes);
    // Every generation is timed, the failing ones too.
    assert_eq!(by("duration", "inference.outcome"), outcomes);
    // What the provider counted, and nothing for a generation it counted nothing of.
    assert_eq!(
        by("tokens", "inference.direction"),
        BTreeMap::from([("input", 412 + 3), ("output", 57 + 9)])
    );
}
