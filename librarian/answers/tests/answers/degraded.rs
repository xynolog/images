//! What a gather and a reference search went without, as each is counted,
//! held to the rows of Protocol's telemetry table that state the counts.

use std::collections::BTreeMap;

use opentelemetry::global;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use serde_json::{Value, json};
use xynolog::protocol_data::service_telemetry_telemetry;
use xynolog_librarian_answers::reads::{Degraded, Projection, SearchSource, SearchesDegraded};
use xynolog_librarian_answers::telemetry::{GatherDegraded, SearchDegraded};

use crate::table::{protocol, wire};

/// The row of the count of this name.
fn row(name: &str) -> Value {
    let table = service_telemetry_telemetry(&protocol()).expect("the telemetry table is read");
    let metrics = wire(&table.metrics);
    let rows: Vec<&Value> = metrics
        .as_array()
        .expect("the metrics are a list")
        .iter()
        .filter(|metric| metric["name"] == name)
        .collect();
    let [row] = rows[..] else {
        panic!("the table has {} rows of {name}", rows.len());
    };
    row.clone()
}

#[test]
fn what_is_gone_without_is_counted_by_the_words_the_telemetry_table_lists() {
    let gathers: Vec<&str> = Projection::ALL.map(Projection::as_str).to_vec();
    let searches: Vec<&str> = SearchSource::ALL.map(SearchSource::as_str).to_vec();
    for (name, key, words) in [
        ("xynolog.gather.degraded", "projection", gathers),
        ("xynolog.search.degraded", "source", searches),
    ] {
        let row = row(name);
        assert_eq!(row["services"], json!(["librarian"]));
        assert_eq!(row["attributes"], json!([{"key": key, "values": words}]));
    }
}

#[test]
fn each_answer_that_went_without_something_adds_one_to_the_count_the_table_names() {
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(exporter.clone()).build())
        .build();
    global::set_meter_provider(provider.clone());

    GatherDegraded.note(Projection::Graph);
    GatherDegraded.note(Projection::Summary);
    GatherDegraded.note(Projection::Summary);
    SearchDegraded.note(SearchSource::Vectors);
    SearchDegraded.note(SearchSource::Scores);
    SearchDegraded.note(SearchSource::Scores);

    provider.force_flush().expect("the metrics are exported");
    let exports = exporter
        .get_finished_metrics()
        .expect("what was exported is read");
    let mut counted = BTreeMap::new();
    for metric in exports
        .last()
        .expect("a flush exports")
        .scope_metrics()
        .filter(|scope| scope.scope().name() == xynolog::telemetry::SCOPE)
        .flat_map(|scope| scope.metrics())
    {
        assert_eq!(row(metric.name())["instrument"], "counter");
        let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric.data() else {
            panic!("{} is no counter: {:?}", metric.name(), metric.data());
        };
        assert!(sum.is_monotonic());
        for point in sum.data_points() {
            let stated: Vec<_> = point
                .attributes()
                .map(|stated| format!("{}={}", stated.key, stated.value))
                .collect();
            let of = format!("{} {}", metric.name(), stated.join(","));
            counted.insert(of, point.value());
        }
    }
    let expected = [
        ("xynolog.gather.degraded projection=graph", 1),
        ("xynolog.gather.degraded projection=summary", 2),
        ("xynolog.search.degraded source=scores", 2),
        ("xynolog.search.degraded source=vectors", 1),
    ];
    assert_eq!(
        counted,
        expected
            .map(|(stated, count)| (stated.to_owned(), count))
            .into()
    );
}
