//! What a gather went without, as it is counted, held to the one row of
//! Protocol's telemetry table that states the count.

use std::collections::BTreeMap;

use opentelemetry::global;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use serde_json::{Value, json};
use xynolog::protocol_data::service_telemetry_telemetry;
use xynolog_librarian_answers::reads::{Degraded, Projection};
use xynolog_librarian_answers::telemetry::GatherDegraded;

use crate::table::{protocol, wire};

/// The row of the count of degraded gathers.
fn row() -> Value {
    let table = service_telemetry_telemetry(&protocol()).expect("the telemetry table is read");
    let metrics = wire(&table.metrics);
    let rows: Vec<&Value> = metrics
        .as_array()
        .expect("the metrics are a list")
        .iter()
        .filter(|metric| metric["name"] == "xynolog.gather.degraded")
        .collect();
    let [row] = rows[..] else {
        panic!("the table has {} rows of degraded gathers", rows.len());
    };
    row.clone()
}

#[test]
fn what_a_gather_went_without_is_counted_by_the_words_the_telemetry_table_lists() {
    let words: Vec<&str> = Projection::ALL
        .into_iter()
        .map(Projection::as_str)
        .collect();
    let row = row();
    assert_eq!(row["services"], json!(["librarian"]));
    assert_eq!(
        row["attributes"],
        json!([{"key": "projection", "values": words}])
    );
}

#[test]
fn each_gather_that_went_without_something_adds_one_to_the_count_the_table_names() {
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(exporter.clone()).build())
        .build();
    global::set_meter_provider(provider.clone());

    GatherDegraded.note(Projection::Graph);
    GatherDegraded.note(Projection::Summary);
    GatherDegraded.note(Projection::Summary);

    provider.force_flush().expect("the metrics are exported");
    let exports = exporter
        .get_finished_metrics()
        .expect("what was exported is read");
    let counted: Vec<_> = exports
        .last()
        .expect("a flush exports")
        .scope_metrics()
        .filter(|scope| scope.scope().name() == xynolog::telemetry::SCOPE)
        .flat_map(|scope| scope.metrics())
        .collect();
    let [metric] = counted[..] else {
        panic!(
            "{} metrics were recorded, and one is counted",
            counted.len()
        );
    };
    let row = row();
    assert_eq!(row["name"], metric.name());
    assert_eq!(row["instrument"], "counter");
    let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric.data() else {
        panic!("{} is no counter: {:?}", metric.name(), metric.data());
    };
    assert!(sum.is_monotonic());
    let by_projection: BTreeMap<String, u64> = sum
        .data_points()
        .map(|point| {
            let stated: Vec<_> = point
                .attributes()
                .map(|stated| format!("{}={}", stated.key, stated.value))
                .collect();
            (stated.join(","), point.value())
        })
        .collect();
    let expected = [("projection=graph", 1), ("projection=summary", 2)];
    assert_eq!(
        by_projection,
        expected
            .map(|(stated, count)| (stated.to_owned(), count))
            .into()
    );
}
