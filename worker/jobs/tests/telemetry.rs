//! What a job tells OpenTelemetry of the calls it makes and of the spans it
//! anchors, against the `xynolog.detection.*` rows of Protocol's
//! `specs/src/service-telemetry/telemetry.json`.
//!
//! The process has one provider of metrics and the tests run at once, so each
//! test works for a knowledge base of its own and reads the data points that
//! name it.

use std::collections::{BTreeMap, BTreeSet};
use std::future::{pending, ready};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use opentelemetry::global;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, Histogram, Metric, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use serde_json::{Value, json};
use xynolog::annotations::reconcile;
use xynolog::protocol_data::service_telemetry_telemetry;
use xynolog::types::{
    KbDid, QuotedText, ReconciledSpan, ServiceTelemetryTelemetryMetricsItemInstrument, TextSpan,
};
use xynolog_inference::client::TokenUsage;
use xynolog_inference::error::{InferenceError, ProviderStatusError, StructuredReadError};
use xynolog_worker_jobs::anchor_audit::note_anchor;
use xynolog_worker_jobs::chunk_plan::{ChunkCallResult, SubdividedCall, call_chunk_subdividing};
use xynolog_worker_jobs::failure::{
    CallError, DeterministicJobError, UnderReportedPiece, YieldCollapseError,
};
use xynolog_worker_jobs::inference_call::InferenceTimeoutError;
use xynolog_worker_jobs::parsers::{read_assessments, read_comments, read_highlights, read_tags};
use xynolog_worker_jobs::telemetry::DetectionLabel;

const PREFIX: &str = "xynolog.detection.";
const CALLS: &str = "xynolog.detection.calls";
const DURATION: &str = "xynolog.detection.call.duration";
const ITEMS: &str = "xynolog.detection.call.items";
const TOKENS: &str = "xynolog.detection.call.tokens";
const ANCHORS: &str = "xynolog.detection.anchors";

// ── what is recorded, read back ─────────────────────────────────────────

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Instrument {
    Counter { monotonic: bool },
    Histogram,
}

/// A metric as it was exported.
struct Recorded {
    instrument: Instrument,
    unit: String,
    description: String,
    points: Vec<Point>,
}

#[derive(Debug, Clone)]
struct Point {
    attributes: BTreeMap<String, String>,
    /// A counter's value, or a histogram's count.
    count: u64,
    /// A histogram's sum.
    sum: f64,
}

fn attributes<'a>(
    each: impl Iterator<Item = &'a opentelemetry::KeyValue>,
) -> BTreeMap<String, String> {
    each.map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
        .collect()
}

fn of_histogram<T: Copy>(histogram: &Histogram<T>, as_f64: fn(T) -> f64) -> Vec<Point> {
    histogram
        .data_points()
        .map(|point| Point {
            attributes: attributes(point.attributes()),
            count: point.count(),
            sum: as_f64(point.sum()),
        })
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
                    sum: 0.0,
                })
                .collect(),
        ),
        AggregatedMetrics::U64(MetricData::Histogram(histogram)) => (
            Instrument::Histogram,
            of_histogram(histogram, |sum| sum as f64),
        ),
        AggregatedMetrics::F64(MetricData::Histogram(histogram)) => {
            (Instrument::Histogram, of_histogram(histogram, |sum| sum))
        }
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

/// The metrics exported now under the SDK's scope, by name, each with the
/// data points of `kb` alone.
fn exported(kb: &KbDid) -> BTreeMap<String, Recorded> {
    let (provider, exporter) = installed();
    provider.force_flush().expect("the metrics are exported");
    let exports = exporter
        .get_finished_metrics()
        .expect("what was exported is read");
    let now = exports.last().expect("a flush exports");
    now.scope_metrics()
        .filter(|scope| scope.scope().name() == xynolog::telemetry::SCOPE)
        .flat_map(|scope| scope.metrics())
        .map(|metric| {
            let mut recorded = recorded(metric);
            recorded.points.retain(|point| {
                point.attributes.get("xynolog.kb").map(String::as_str) == Some(kb.as_str())
            });
            (metric.name().to_owned(), recorded)
        })
        .collect()
}

/// What `kb`'s points of the metric `name` hold, by the values of `keys`.
fn by<const N: usize>(
    kb: &KbDid,
    name: &str,
    keys: [&str; N],
) -> BTreeMap<[String; N], (u64, f64)> {
    exported(kb)
        .remove(name)
        .map(|recorded| recorded.points)
        .unwrap_or_default()
        .into_iter()
        .map(|point| {
            let values = keys.map(|key| point.attributes[key].clone());
            (values, (point.count, point.sum))
        })
        .collect()
}

/// The calls `kb`'s descents made, by what each is filed under: how it ended,
/// how many times its piece had been halved, and whether it was a second
/// asking.
fn calls(kb: &KbDid) -> Vec<(String, String)> {
    let filed = by(
        kb,
        CALLS,
        ["detection.outcome", "detection.depth", "detection.reroll"],
    );
    filed
        .into_iter()
        .map(|([outcome, depth, reroll], (count, _))| {
            let second = if reroll == "true" { " again" } else { "" };
            (format!("{outcome} at {depth}{second}"), count.to_string())
        })
        .collect()
}

/// What `calls` answers where these and no others were made.
fn counted<const N: usize>(calls: [(&str, u64); N]) -> Vec<(String, String)> {
    calls
        .into_iter()
        .map(|(filed, count)| (filed.to_owned(), count.to_string()))
        .collect()
}

/// A knowledge base of a test's own.
fn kb_named(name: &str) -> KbDid {
    installed();
    KbDid::new(format!("did:web:{name}.example")).expect("a knowledge base's DID")
}

// ── the calls of a descent ──────────────────────────────────────────────

/// A piece whose own half is under the size floor: cut off, it is asked once
/// more rather than halved.
fn small() -> String {
    "a".repeat(400)
}

/// A piece whose own half is over the size floor, and cuts it in two or
/// more: one that can descend.
fn large() -> String {
    (0..200)
        .map(|number| format!("passage {number} lorem ipsum dolor sit amet "))
        .collect()
}

fn answer(items: &[&str], usage: Option<TokenUsage>) -> ChunkCallResult {
    ChunkCallResult {
        items: items.iter().map(|item| json!(item)).collect(),
        usage,
        counted: None,
    }
}

fn cut_off() -> CallError {
    DeterministicJobError::new("truncated (max_tokens)".to_owned()).into()
}

fn out_of_time() -> CallError {
    InferenceTimeoutError::new("bound".to_owned()).into()
}

fn went_away() -> CallError {
    InferenceError::from(ProviderStatusError::new("away".to_owned(), 503)).into()
}

fn collapsed() -> CallError {
    YieldCollapseError::new(
        "found 3 of 50 counted mentions".to_owned(),
        vec![],
        UnderReportedPiece {
            found: 3,
            counted: 50,
            piece_chars: 400,
        },
    )
    .into()
}

/// Descend into `piece`, each call answered by `call`, which is told how many
/// were made before it and the piece it is about.
async fn descend(
    kb: &KbDid,
    label: DetectionLabel,
    piece: &str,
    mut call: impl FnMut(usize, &str) -> Result<ChunkCallResult, CallError>,
) -> Result<SubdividedCall, CallError> {
    let mut made = 0;
    call_chunk_subdividing(
        kb,
        label,
        piece,
        16,
        |piece: String| {
            made += 1;
            ready(call(made - 1, &piece))
        },
        |_| {},
        |_| {},
    )
    .await
}

#[tokio::test]
async fn a_call_that_answers_is_counted_once_with_its_proposals_and_what_the_provider_counted() {
    let kb = kb_named("answers");
    let usage = TokenUsage {
        input_tokens: 1200,
        output_tokens: 340,
    };
    descend(&kb, DetectionLabel::Highlight, &large(), |_, _| {
        Ok(answer(&["a", "b"], Some(usage)))
    })
    .await
    .expect("the call answers");

    assert_eq!(calls(&kb), counted([("success at 0", 1)]));
    let highlight = || ["highlight".to_owned()];
    assert_eq!(
        by(&kb, ITEMS, ["detection.label"]),
        BTreeMap::from([(highlight(), (1, 2.0))])
    );
    assert_eq!(
        by(&kb, TOKENS, ["detection.direction"]),
        BTreeMap::from([
            (["input".to_owned()], (1, 1200.0)),
            (["output".to_owned()], (1, 340.0)),
        ])
    );
    assert_eq!(by(&kb, DURATION, ["detection.label"])[&highlight()].0, 1);
}

#[tokio::test(start_paused = true)]
async fn a_call_is_timed_in_milliseconds_from_its_beginning_to_its_end() {
    let kb = kb_named("timed");
    call_chunk_subdividing(
        &kb,
        DetectionLabel::Highlight,
        &small(),
        16,
        |_| async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            Ok(answer(&[], None))
        },
        |_| {},
        |_| {},
    )
    .await
    .expect("the call answers");
    assert_eq!(
        by(&kb, DURATION, ["detection.outcome"]),
        BTreeMap::from([(["success".to_owned()], (1, 250.0))])
    );
}

#[tokio::test]
async fn a_call_its_provider_did_not_count_adds_no_tokens() {
    let kb = kb_named("uncounted");
    descend(&kb, DetectionLabel::Assessment, &large(), |_, _| {
        Ok(answer(&["a"], None))
    })
    .await
    .expect("the call answers");
    assert_eq!(calls(&kb), counted([("success at 0", 1)]));
    assert!(by(&kb, TOKENS, ["detection.direction"]).is_empty());
}

#[tokio::test]
async fn the_call_that_failed_and_each_smaller_one_asked_in_its_place_are_counted() {
    let kb = kb_named("descends");
    let mut made = 0;
    let whole = large();
    descend(&kb, DetectionLabel::Reference, &whole, |_, piece| {
        made += 1;
        if piece == whole {
            Err(cut_off())
        } else {
            Ok(answer(&["x"], None))
        }
    })
    .await
    .expect("each smaller piece answers");
    assert!(made > 2);
    // The call paid for and thrown away is in the count, beside the ones that replaced it one level down.
    assert_eq!(
        calls(&kb),
        counted([("success at 1", made - 1), ("truncated at 0", 1)])
    );
}

#[tokio::test]
async fn the_second_asking_of_a_piece_too_small_to_halve_is_marked_as_one() {
    let kb = kb_named("again");
    descend(&kb, DetectionLabel::Tag, &small(), |made, _| match made {
        0 => Err(cut_off()),
        _ => Ok(answer(&["ok"], None)),
    })
    .await
    .expect("the second asking answers");
    assert_eq!(
        calls(&kb),
        counted([("success at 0 again", 1), ("truncated at 0", 1)])
    );
}

#[tokio::test]
async fn a_collapse_is_counted_as_one_and_not_as_a_cut_off_reply_though_the_piece_is_kept() {
    let kb = kb_named("collapses");
    descend(&kb, DetectionLabel::Reference, &small(), |_, _| {
        Err(collapsed())
    })
    .await
    .expect("the piece is kept");
    assert_eq!(calls(&kb), counted([("collapsed at 0", 1)]));
}

#[tokio::test]
async fn a_call_that_ran_out_of_time_is_counted_as_that_at_each_level_it_was_asked_at() {
    let kb = kb_named("slow");
    descend(&kb, DetectionLabel::Comment, &large(), |_, _| {
        Err(out_of_time())
    })
    .await
    .expect_err("no piece answers in time");
    assert_eq!(
        calls(&kb),
        counted([
            ("timeout at 0", 1),
            ("timeout at 1", 1),
            ("timeout at 2", 1)
        ])
    );
}

#[tokio::test]
async fn any_other_failure_is_counted_as_an_error() {
    // A plain failure, and an unreadable reply no smaller piece can fix.
    let unreadable = InferenceError::from(StructuredReadError::new("no array", "stop_sequence"));
    for (name, failure) in [("away", went_away()), ("unreadable", unreadable.into())] {
        let kb = kb_named(name);
        let raised = descend(&kb, DetectionLabel::Assessment, &large(), |_, _| {
            Err(failure.clone())
        })
        .await
        .expect_err("the failure is raised");
        assert_eq!(raised.to_string(), failure.to_string());
        assert_eq!(calls(&kb), counted([("error at 0", 1)]), "{name}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_its_caller_cancelled_is_counted_as_an_error() {
    let kb = kb_named("cancelled");
    let piece = large();
    let never = call_chunk_subdividing(
        &kb,
        DetectionLabel::Tag,
        &piece,
        16,
        |_| pending(),
        |_| {},
        |_| {},
    );
    tokio::time::timeout(Duration::from_secs(1), never)
        .await
        .expect_err("the call never ends");
    assert_eq!(calls(&kb), counted([("error at 0", 1)]));
}

// ── the spans anchored ──────────────────────────────────────────────────

const TEXT: &str = "Ada met Babbage in London. London ignored them. Ada went home.";

/// How many anchors `kb`'s jobs counted, by what was anchored and how.
fn anchors(kb: &KbDid) -> BTreeMap<[String; 2], u64> {
    by(kb, ANCHORS, ["detection.label", "anchor.method"])
        .into_iter()
        .map(|(filed, (count, _))| (filed, count))
        .collect()
}

#[test]
fn every_span_found_is_counted_by_its_kind_and_by_how_it_was_found() {
    // Each kind of reply: how it is read, and the member its kind requires beside `exact`.
    type Read = fn(&KbDid, &[Value]) -> (Vec<(u64, u64, String)>, u64);
    let kinds: [(&str, Option<&str>, Read); 4] = [
        ("highlight", None, |kb, elements| {
            let read = read_highlights(kb, elements, TEXT);
            (
                read.matches.into_iter().map(of_span).collect(),
                read.dropped,
            )
        }),
        ("comment", Some("comment"), |kb, elements| {
            let read = read_comments(kb, elements, TEXT);
            let matches = read.matches.into_iter();
            (matches.map(|it| of_span(it.span)).collect(), read.dropped)
        }),
        ("assessment", Some("assessment"), |kb, elements| {
            let read = read_assessments(kb, elements, TEXT);
            let matches = read.matches.into_iter();
            (matches.map(|it| of_span(it.span)).collect(), read.dropped)
        }),
        ("tag", None, |kb, elements| {
            let read = read_tags(kb, elements, TEXT, "Place");
            let matches = read.matches.into_iter();
            (matches.map(|it| of_span(it.span)).collect(), read.dropped)
        }),
    ];
    for (label, required, read) in kinds {
        let kb = kb_named(&format!("read-{label}"));
        let mut elements = [
            // Once in the text; twice, and the model says which; twice, and it says nothing; not as the text has it.
            json!({"exact": "Babbage"}),
            json!({"exact": "London", "prefix": "London. "}),
            json!({"exact": "Ada"}),
            json!({"exact": "babbage"}),
            json!({"exact": "Lovelace was never here at all."}),
        ];
        if let Some(member) = required {
            for element in &mut elements {
                element[member] = json!("Said.");
            }
        }
        let (matches, dropped) = read(&kb, &elements);
        assert_eq!(
            matches,
            [
                (8, 15, "Babbage".to_owned()),
                (27, 33, "London".to_owned()),
                (0, 3, "Ada".to_owned()),
                (8, 15, "Babbage".to_owned()),
            ],
            "{label}"
        );
        assert_eq!(dropped, 1, "{label}");
        let each = [
            "unique-match",
            "context-recovered",
            "first-of-many",
            "fuzzy-match",
        ];
        assert_eq!(
            anchors(&kb),
            each.map(|method| ([label.to_owned(), method.to_owned()], 1))
                .into(),
            "{label}"
        );
    }
}

fn of_span(span: TextSpan) -> (u64, u64, String) {
    (span.start, span.end, span.exact)
}

/// A span found in each of the ways one is.
fn found_each_way() -> Vec<ReconciledSpan> {
    let quoted = |exact: &str, prefix: Option<&str>| QuotedText {
        prefix: prefix.map(str::to_owned),
        ..QuotedText::new(exact)
    };
    [
        quoted("Babbage", None),
        quoted("London", Some("London. ")),
        quoted("Ada", None),
        quoted("babbage", None),
    ]
    .iter()
    .map(|quoted| reconcile(TEXT, quoted).expect("the text has the words"))
    .collect()
}

const LABELS: [DetectionLabel; 5] = [
    DetectionLabel::Highlight,
    DetectionLabel::Comment,
    DetectionLabel::Assessment,
    DetectionLabel::Tag,
    DetectionLabel::Reference,
];

// ── the table ───────────────────────────────────────────────────────────

#[tokio::test]
async fn what_is_recorded_is_what_the_table_lists() {
    let kb = kb_named("the-table");
    // A call of every label, ended every way, a second asking among them, and one its provider counted.
    let usage = Some(TokenUsage {
        input_tokens: 9,
        output_tokens: 3,
    });
    for (label, first) in LABELS.into_iter().zip([
        None,
        Some(cut_off()),
        Some(out_of_time()),
        Some(went_away()),
        Some(collapsed()),
    ]) {
        // What each descent ends in is held above: here only what it records.
        let _ = descend(&kb, label, &small(), |made, _| match (&first, made) {
            (Some(failure), 0) => Err(failure.clone()),
            (Some(failure @ CallError::TimedOut(_)), _) => Err(failure.clone()),
            _ => Ok(answer(&["a"], usage)),
        })
        .await;
    }
    // And a span of every label found every way.
    let found = found_each_way();
    for label in LABELS {
        for found in &found {
            note_anchor(&kb, label, "as quoted", found);
        }
    }
    assert_eq!(anchors(&kb).len(), LABELS.len() * found.len());
    assert!(anchors(&kb).values().all(|count| *count == 1));

    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let listed: BTreeMap<String, _> = service_telemetry_telemetry(&protocol)
        .expect("the telemetry table is read as its type")
        .metrics
        .into_iter()
        .filter(|row| row.name.starts_with(PREFIX))
        .map(|row| (row.name.clone(), row))
        .collect();
    assert_eq!(
        listed.keys().map(String::as_str).collect::<Vec<_>>(),
        [ANCHORS, DURATION, ITEMS, TOKENS, CALLS]
    );
    let mut exported = exported(&kb);
    let recorded: BTreeSet<&String> = exported
        .keys()
        .filter(|name| name.starts_with(PREFIX))
        .collect();
    assert_eq!(recorded, listed.keys().collect());

    for (name, row) in &listed {
        let metric = exported
            .remove(name)
            .expect("each listed metric was recorded");
        let instrument = match row.instrument {
            ServiceTelemetryTelemetryMetricsItemInstrument::Counter => {
                Instrument::Counter { monotonic: true }
            }
            ServiceTelemetryTelemetryMetricsItemInstrument::Histogram => Instrument::Histogram,
            other => panic!("{name} is listed as a {other:?}, which nothing here records"),
        };
        assert_eq!(metric.instrument, instrument, "{name}");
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
        for point in &metric.points {
            let carried: BTreeSet<&str> = point.attributes.keys().map(String::as_str).collect();
            assert_eq!(carried, keys, "{name}");
        }
        for attribute in &row.attributes {
            let Some(values) = &attribute.values else {
                continue;
            };
            // As an exporter writes each: the words of a text, and `true` or `false`.
            let values: BTreeSet<String> = values
                .iter()
                .map(|value| {
                    let value = serde_json::to_value(value).expect("a listed value is JSON");
                    value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned)
                })
                .collect();
            let seen: BTreeSet<String> = metric
                .points
                .iter()
                .map(|point| point.attributes[&attribute.key].clone())
                .collect();
            // Every call is counted, timed and its proposals recorded, so each of those is filed under every value.
            // Tokens are an answered call's alone, and only the direction has every value there.
            if name == TOKENS && attribute.key != "detection.direction" {
                assert!(seen.is_subset(&values), "{name}: {seen:?} of {values:?}");
            } else {
                assert_eq!(seen, values, "{name}: {}", attribute.key);
            }
        }
    }
}
