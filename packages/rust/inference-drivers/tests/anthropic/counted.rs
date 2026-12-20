//! Each generation counted once, by how it ended, with the tokens the
//! provider counted of it (T3), against the `xynolog.inference.*` rows of
//! Protocol's `service-telemetry/telemetry.json`, as `test_telemetry.py`
//! holds Python's driver to them.

use std::collections::BTreeMap;

use opentelemetry::global;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use serde_json::json;
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::anthropic::AnthropicInferenceClient;

use crate::api::{Anthropic, reply};
use crate::{PLAYED_KEY, STREAMED, WHOLE, element};

/// A model no other test asks, so that what is counted of it is this test's.
const COUNTED: &str = "claude-counted";

/// What `name` holds of the model, by the value of its attribute `key`: a
/// counter's value, or a histogram's count.
fn held(exporter: &InMemoryMetricExporter, name: &str, key: &str) -> BTreeMap<String, u64> {
    let exports = exporter.get_finished_metrics().expect("the metrics");
    let mut held = BTreeMap::new();
    let mut add = |attributes: BTreeMap<String, String>, count: u64| {
        if attributes.get("inference.model").map(String::as_str) == Some(COUNTED) {
            assert_eq!(attributes["inference.provider"], "anthropic");
            *held.entry(attributes[key].clone()).or_default() += count;
        }
    };
    let read = |each: &mut dyn Iterator<Item = &opentelemetry::KeyValue>| {
        each.map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
            .collect::<BTreeMap<_, _>>()
    };
    let metrics = exports
        .last()
        .expect("a flush exports")
        .scope_metrics()
        .flat_map(|scope| scope.metrics())
        .filter(|metric| metric.name() == name);
    for metric in metrics {
        match metric.data() {
            AggregatedMetrics::U64(MetricData::Sum(sum)) => {
                for point in sum.data_points() {
                    add(read(&mut point.attributes()), point.value());
                }
            }
            AggregatedMetrics::F64(MetricData::Histogram(histogram)) => {
                for point in histogram.data_points() {
                    add(read(&mut point.attributes()), point.count());
                }
            }
            other => panic!("{name} is neither a counter nor a histogram: {other:?}"),
        }
    }
    held
}

#[tokio::test]
async fn each_generation_is_counted_once_by_how_it_ended_with_the_tokens_it_was_answered_with() {
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(exporter.clone()).build())
        .build();
    global::set_meter_provider(provider.clone());

    let counted = |text: &str, read: u64, written: u64| {
        reply(text).counted(json!({"input_tokens": read, "output_tokens": written}))
    };
    let played = Anthropic::stood_in().await;
    let client = AnthropicInferenceClient::new(COUNTED, &played.origin, PLAYED_KEY)
        .expect("a client is made");
    let text = async |max_tokens: u64| client.generate_text("p", max_tokens, 0.0).await;
    let array = async || {
        client
            .generate_structured("p", WHOLE, 0.0, &element())
            .await
    };

    // Answered: at once, at the third asking, and as a stream.
    played.script([counted("ok", 4000, 500)]);
    text(WHOLE).await.expect("text");
    played.script([
        Anthropic::refused(529, "not now"),
        Anthropic::refused(529, "not now"),
    ]);
    played.script([counted("[]", 127, 71)]);
    array().await.expect("an array");
    played.script([counted("ok", 1, 2)]);
    text(STREAMED).await.expect("text");

    // Failed, with the tokens the provider counted of an answer that is none.
    played.script([counted("no array", 10, 5)]);
    array().await.expect_err("no array");
    played.script([counted("", 7, 3)]);
    text(WHOLE).await.expect_err("no text");
    played.script([counted("[]", 9, 4).stopped(Some("refusal"))]);
    text(WHOLE).await.expect_err("an answer withheld");

    // Failed, with none: no answer was one to count.
    played.script([Anthropic::refused(400, "no")]);
    text(WHOLE).await.expect_err("a refusal");

    provider.force_flush().expect("the metrics are exported");
    let by = |pairs: [(&str, u64); 2]| {
        BTreeMap::from(pairs.map(|(name, count)| (name.to_owned(), count)))
    };
    assert_eq!(
        held(&exporter, "xynolog.inference.calls", "inference.outcome"),
        by([("success", 3), ("error", 4)])
    );
    assert_eq!(
        held(&exporter, "xynolog.inference.duration", "inference.outcome"),
        by([("success", 3), ("error", 4)])
    );
    assert_eq!(
        held(&exporter, "xynolog.inference.tokens", "inference.direction"),
        by([
            ("input", 4000 + 127 + 1 + 10 + 7 + 9),
            ("output", 500 + 71 + 2 + 5 + 3 + 4),
        ])
    );
}
