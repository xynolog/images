//! What a job told OpenTelemetry, read back.
//!
//! The process has one provider of each kind and the tests run at once, so a
//! test that reads what was recorded works for a knowledge base of its own,
//! and reads what names it.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use opentelemetry::{KeyValue, global};
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use xynolog::types::KbDid;

/// What a span or a count is filed under, as text.
pub type Attributes = BTreeMap<String, String>;

struct Installed {
    tracing: SdkTracerProvider,
    spans: InMemorySpanExporter,
    metering: SdkMeterProvider,
    metrics: InMemoryMetricExporter,
}

/// The process's telemetry, exported to memory. The first call installs it:
/// a test that reads what its job recorded calls this before the job.
fn installed() -> &'static Installed {
    static INSTALLED: OnceLock<Installed> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let spans = InMemorySpanExporter::default();
        let tracing = SdkTracerProvider::builder()
            .with_simple_exporter(spans.clone())
            .build();
        global::set_tracer_provider(tracing.clone());
        let metrics = InMemoryMetricExporter::default();
        let metering = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(metrics.clone()).build())
            .build();
        global::set_meter_provider(metering.clone());
        Installed {
            tracing,
            spans,
            metering,
            metrics,
        }
    })
}

/// A knowledge base named `name`, whose telemetry will be read.
pub fn recorded_kb(name: &str) -> KbDid {
    installed();
    KbDid::new(format!("did:web:{name}.test.local")).expect("a knowledge base's DID")
}

fn said<'a>(attributes: impl IntoIterator<Item = &'a KeyValue>) -> Attributes {
    attributes
        .into_iter()
        .map(|said| (said.key.to_string(), said.value.to_string()))
        .collect()
}

fn names(attributes: &Attributes, kb: &KbDid) -> bool {
    attributes.get("xynolog.kb").map(String::as_str) == Some(kb.as_str())
}

/// The spans that name `kb`, in the order they ended, each with its
/// attributes as text.
pub fn spans_of(kb: &KbDid) -> Vec<(SpanData, Attributes)> {
    let installed = installed();
    installed
        .tracing
        .force_flush()
        .expect("the spans are exported");
    installed
        .spans
        .get_finished_spans()
        .expect("the spans are kept")
        .into_iter()
        .map(|span| {
            let attributes = said(&span.attributes);
            (span, attributes)
        })
        .filter(|(_, attributes)| names(attributes, kb))
        .collect()
}

/// What the metric `named` counted for `kb`, by what each count is filed
/// under beside the knowledge base: a counter's value, or how many values a
/// histogram took.
pub fn counted(kb: &KbDid, named: &str) -> Vec<(Attributes, u64)> {
    let installed = installed();
    installed
        .metering
        .force_flush()
        .expect("the metrics are exported");
    let exported = installed
        .metrics
        .get_finished_metrics()
        .expect("the metrics are kept");
    let Some(latest) = exported.last() else {
        return Vec::new();
    };
    latest
        .scope_metrics()
        .flat_map(|scope| scope.metrics())
        .filter(|metric| metric.name() == named)
        .flat_map(|metric| match metric.data() {
            AggregatedMetrics::U64(MetricData::Sum(sum)) => sum
                .data_points()
                .map(|point| (said(point.attributes()), point.value()))
                .collect::<Vec<_>>(),
            AggregatedMetrics::F64(MetricData::Histogram(histogram)) => histogram
                .data_points()
                .map(|point| (said(point.attributes()), point.count()))
                .collect(),
            _ => panic!("{named} is a counter of whole numbers or a histogram of others"),
        })
        .filter(|(attributes, _)| names(attributes, kb))
        .map(|(mut attributes, count)| {
            attributes.remove("xynolog.kb");
            (attributes, count)
        })
        .collect()
}
