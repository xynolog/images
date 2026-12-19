//! The telemetry a process exports over OTLP/HTTP: its spans and metrics, the
//! instruments every process shares, and the readings it takes of itself.
//!
//! It reads the environment itself and configures the SDK from the values:
//! a resource built on an empty one, holding only the service's name, its
//! version and the knowledge base it serves, and an explicit endpoint, so no
//! standard variable changes what a service's telemetry table promises. With
//! neither an endpoint nor the console exporter, or with the SDK disabled,
//! nothing is exported and no trace context travels. What it builds it
//! registers as the process's (`opentelemetry::global`), which is what
//! `xynolog-telemetry`'s spans and the transport's count report to. A
//! service's own instruments are made on `meter()`.

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Meter, MeterProvider as _};
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::{BatchSpanProcessor, SdkTracerProvider};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use xynolog::service_texts::{
    service_telemetry_log_lines_supervisor_counted,
    service_telemetry_telemetry_resource_service_name,
};

const DEFAULT_METRIC_EXPORT_INTERVAL: Duration = Duration::from_millis(30_000);

struct Telemetry {
    tracer_provider: SdkTracerProvider,
    meter_provider: SdkMeterProvider,
    meter: Meter,
    abnormal_exits: Counter<u64>,
    emits: Counter<u64>,
    /// How long it waits between one export of metrics and the next.
    interval: Duration,
}

static TELEMETRY: OnceLock<Option<Telemetry>> = OnceLock::new();

fn telemetry() -> Option<&'static Telemetry> {
    TELEMETRY.get().and_then(Option::as_ref)
}

/// Start exporting, as the environment says, as `service`'s name in the
/// telemetry table (unless `OTEL_SERVICE_NAME` says otherwise) at `version`, for `kb`: the DID of the
/// knowledge base the process serves (`xynolog::identity::kb_did` of its
/// domain), or none, for a process that serves none. Call
/// once, before the runtime starts: the OTLP exporter's HTTP client runs
/// threads of its own.
pub fn initialize(service: &str, version: &str, kb: Option<&str>) -> Result<(), String> {
    let configured = configure(service, version, kb)?;
    if TELEMETRY.set(configured).is_err() {
        panic!("telemetry is initialized once");
    }
    install_fatal_hook();
    if let Some(t) = telemetry() {
        // The process's telemetry is what any library in it reports to.
        opentelemetry::global::set_tracer_provider(t.tracer_provider.clone());
        opentelemetry::global::set_meter_provider(t.meter_provider.clone());
        opentelemetry::global::set_text_map_propagator(TraceContextPropagator::new());
        register_process_start();
        register_runtime_gauges();
    }
    Ok(())
}

fn configure(service: &str, version: &str, kb: Option<&str>) -> Result<Option<Telemetry>, String> {
    if std::env::var("OTEL_SDK_DISABLED").is_ok_and(|v| v == "true") {
        return Ok(None);
    }
    let endpoint = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
        .ok()
        .filter(|e| !e.is_empty());
    let console = std::env::var("OTEL_CONSOLE_EXPORTER").is_ok_and(|v| v == "true");
    if endpoint.is_none() && !console {
        return Ok(None);
    }
    let service_name = service_name(std::env::var("OTEL_SERVICE_NAME").ok(), service);
    let resource = resource(service_name, version, kb);

    let url = |path: &str| {
        endpoint
            .as_ref()
            .map(|e| format!("{}/{path}", e.trim_end_matches('/')))
    };
    let spans = match url("v1/traces") {
        Some(url) => BatchSpanProcessor::builder(
            opentelemetry_otlp::SpanExporter::builder()
                .with_http()
                .with_endpoint(url)
                .build()
                .map_err(|e| format!("the OTLP span exporter: {e}"))?,
        )
        .build(),
        None => BatchSpanProcessor::builder(opentelemetry_stdout::SpanExporter::default()).build(),
    };
    let tracer_provider = SdkTracerProvider::builder()
        .with_resource(resource.clone())
        .with_span_processor(spans)
        .build();

    let interval = std::env::var("OTEL_METRIC_EXPORT_INTERVAL")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_METRIC_EXPORT_INTERVAL);
    let metrics_to_console = std::env::var("OTEL_METRICS_EXPORTER")
        .ok()
        .is_some_and(|v| v == "console");
    let metrics = SdkMeterProvider::builder().with_resource(resource);
    let meter_provider = match url("v1/metrics").filter(|_| !metrics_to_console) {
        Some(url) => metrics.with_reader(
            PeriodicReader::builder(
                opentelemetry_otlp::MetricExporter::builder()
                    .with_http()
                    .with_endpoint(url)
                    .build()
                    .map_err(|e| format!("the OTLP metric exporter: {e}"))?,
            )
            .with_interval(interval)
            .build(),
        ),
        None => metrics.with_reader(
            PeriodicReader::builder(opentelemetry_stdout::MetricExporter::default())
                .with_interval(interval)
                .build(),
        ),
    }
    .build();

    let meter = meter_provider.meter("xynolog");
    Ok(Some(Telemetry {
        abnormal_exits: meter
            .u64_counter("xynolog.process.abnormal_exit")
            .with_description("Process terminations that were not a clean shutdown")
            .build(),
        emits: meter
            .u64_counter("xynolog.bus.emit")
            .with_description("Emits accepted")
            .build(),
        meter,
        tracer_provider,
        meter_provider,
        interval,
    }))
}

/// The `service.name` exported: what `OTEL_SERVICE_NAME` states, or
/// `service`'s name in the telemetry table where it is unset or empty.
fn service_name(stated: Option<String>, service: &str) -> String {
    stated
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| service_telemetry_telemetry_resource_service_name(service))
}

/// What every span and metric is exported under: the service's name, its
/// version, and the DID of the knowledge base it serves, when it serves one.
fn resource(service_name: String, version: &str, kb: Option<&str>) -> Resource {
    Resource::builder_empty()
        .with_attributes(
            [
                KeyValue::new("service.name", service_name),
                KeyValue::new("service.version", version.to_owned()),
            ]
            .into_iter()
            .chain(kb.map(|kb| KeyValue::new("xynolog.kb", kb.to_owned()))),
        )
        .build()
}

/// Export what is buffered and stop, bounded: a collector that does not
/// answer cannot hold the process open.
pub fn shutdown(within: Duration) {
    let Some(t) = telemetry() else { return };
    let (tracer_provider, meter_provider) = (t.tracer_provider.clone(), t.meter_provider.clone());
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tracer_provider.shutdown();
        let _ = meter_provider.shutdown();
        let _ = done.send(());
    });
    let _ = finished.recv_timeout(within);
}

// ── Metrics ──────────────────────────────────────────────────────────────

/// `xynolog.bus.emit`: an emit a gateway accepted.
pub fn record_bus_emit(channel: &str, scope: Option<&str>) {
    let Some(t) = telemetry() else { return };
    t.emits
        .add(1, &xynolog::telemetry::on_the_bus(channel, scope));
}

/// The meter a service makes its own instruments on, when it exports.
pub fn meter() -> Option<&'static Meter> {
    telemetry().map(|t| &t.meter)
}

/// A gauge, `name`, of what `ask` last answered, when the process exports:
/// it is asked once now and again once in each export interval. Where it
/// answers nothing the gauge says nothing until it answers again: a number
/// answered before says nothing of now.
pub fn sample<A, F>(name: &'static str, description: &'static str, ask: A)
where
    A: Fn() -> F + Send + 'static,
    F: Future<Output = Option<u64>> + Send,
{
    let Some(t) = telemetry() else { return };
    let latest: Arc<Mutex<Option<u64>>> = Arc::default();
    let observed = latest.clone();
    t.meter
        .u64_observable_gauge(name)
        .with_description(description)
        .with_callback(move |observer| {
            if let Some(value) = *observed.lock().unwrap_or_else(|p| p.into_inner()) {
                observer.observe(value, &[]);
            }
        })
        .build();
    let interval = t.interval;
    tokio::spawn(async move {
        let mut every = tokio::time::interval(interval);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            every.tick().await;
            let answered = ask().await;
            *latest.lock().unwrap_or_else(|p| p.into_inner()) = answered;
        }
    });
}

/// `xynolog.process.restarts`: the lives the supervisor recorded, less one.
/// Only under a supervisor; unreadable, the gauge reports nothing, never zero.
pub fn register_supervisor_restarts() {
    let Some(t) = telemetry() else { return };
    let (Some(events), Some(name)) = (
        std::env::var("SUPERVISE_EVENTS").ok(),
        std::env::var("SUPERVISE_NAME").ok(),
    ) else {
        return;
    };
    if events.is_empty() || name.is_empty() {
        return;
    }
    let marker = service_telemetry_log_lines_supervisor_counted(&name);
    t.meter
        .u64_observable_gauge("xynolog.process.restarts")
        .with_description("Times the supervisor has restarted this service")
        .with_callback(move |observer| {
            if let Ok(log) = std::fs::read_to_string(&events) {
                let lives = log.lines().filter(|line| line.contains(&marker)).count() as u64;
                observer.observe(lives.saturating_sub(1), &[]);
            }
        })
        .build();
}

fn register_process_start() {
    let Some(t) = telemetry() else { return };
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    t.meter
        .u64_observable_gauge("xynolog.process.start_time")
        .with_description("Unix seconds at which this process started; a change means it restarted")
        .with_unit("s")
        .with_callback(move |observer| observer.observe(started, &[]))
        .build();
}

// ── The process's own readings ───────────────────────────────────────────

/// How late the runtime woke a task that asked to sleep 10 ms: time the
/// process could not serve anything. One window per reader, each reset when read.
struct Lag {
    windows: [Mutex<Vec<f64>>; 2],
}

static LAG: Lag = Lag {
    windows: [Mutex::new(Vec::new()), Mutex::new(Vec::new())],
};
const EXPORT_WINDOW: usize = 0;
const LOG_WINDOW: usize = 1;
const LAG_RESOLUTION: Duration = Duration::from_millis(10);
const LAG_WINDOW_SAMPLES: usize = 100_000;

/// Mean, 99th percentile and maximum, in milliseconds, of a window; emptied.
fn drain(window: usize) -> Option<(f64, f64, f64)> {
    let mut samples = std::mem::take(
        &mut *LAG.windows[window]
            .lock()
            .unwrap_or_else(|p| p.into_inner()),
    );
    if samples.is_empty() {
        return None;
    }
    samples.sort_by(f64::total_cmp);
    let mean = samples.iter().sum::<f64>() / samples.len() as f64;
    let p99 = samples[((samples.len() as f64 * 0.99).ceil() as usize).saturating_sub(1)];
    Some((mean, p99, samples[samples.len() - 1]))
}

/// Sample the runtime's lag for as long as it runs, and log a summary every 30 s.
pub fn sample_lag() {
    tokio::spawn(async {
        loop {
            let asked = Instant::now();
            tokio::time::sleep(LAG_RESOLUTION).await;
            let late = asked.elapsed().saturating_sub(LAG_RESOLUTION).as_secs_f64() * 1000.0;
            for window in &LAG.windows {
                let mut samples = window.lock().unwrap_or_else(|p| p.into_inner());
                if samples.len() < LAG_WINDOW_SAMPLES {
                    samples.push(late);
                }
            }
        }
    });
    tokio::spawn(async {
        let mut every = tokio::time::interval(Duration::from_secs(30));
        every.tick().await;
        loop {
            every.tick().await;
            if let Some((mean, p99, max)) = drain(LOG_WINDOW) {
                let round = |ms: f64| (ms * 10.0).round() / 10.0;
                let fields = serde_json::json!({ "component": "event-loop-monitor", "meanMs": round(mean), "p99Ms": round(p99), "maxMs": round(max) });
                if p99 > 100.0 {
                    xynolog_logging::warn("event-loop delay", fields);
                } else {
                    xynolog_logging::info("event-loop delay", fields);
                }
            }
        }
    });
}

/// How much of the process is resident now, in bytes, as the kernel states
/// it. None where it states nothing.
///
/// What a service writes beside a line of its log, where the line ends a
/// piece of work that holds much: memory that is let go of between two such
/// lines falls back, and memory that is kept climbs, line by line.
pub fn resident_bytes() -> Option<u64> {
    process_status("VmRSS:")
}

/// `name`'s value in /proc/self/status, in bytes.
fn process_status(name: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(name))?;
    let kb: u64 = line[name.len()..]
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kb * 1024)
}

/// The memory the process may use before it is killed: its cgroup's limit.
fn memory_limit() -> Option<u64> {
    [
        "/sys/fs/cgroup/memory.max",
        "/sys/fs/cgroup/memory/memory.limit_in_bytes",
    ]
    .iter()
    .find_map(|path| {
        std::fs::read_to_string(path)
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    })
    .filter(|limit| *limit < u64::MAX / 2)
}

fn register_runtime_gauges() {
    let Some(t) = telemetry() else { return };
    let runtime = t.meter_provider.meter("xynolog-runtime");
    runtime
        .f64_observable_gauge("xynolog.runtime.event_loop.lag")
        .with_description("How late the runtime woke a sleeping task, over the last export interval. Time the process could not serve anything.")
        .with_unit("ms")
        .with_callback(|observer| {
            if let Some((mean, p99, max)) = drain(EXPORT_WINDOW) {
                observer.observe(mean, &[KeyValue::new("lag.stat", "mean")]);
                observer.observe(p99, &[KeyValue::new("lag.stat", "p99")]);
                observer.observe(max, &[KeyValue::new("lag.stat", "max")]);
            }
        })
        .build();
    runtime
        .u64_observable_gauge("xynolog.runtime.heap")
        .with_description(
            "Process memory by kind: in use, reserved for data, the cgroup's limit, and resident.",
        )
        .with_unit("By")
        .with_callback(|observer| {
            observer.observe(
                crate::alloc::in_use() as u64,
                &[KeyValue::new("heap.stat", "used")],
            );
            if let Some(total) = process_status("VmData:") {
                observer.observe(total, &[KeyValue::new("heap.stat", "total")]);
            }
            if let Some(limit) = memory_limit() {
                observer.observe(limit, &[KeyValue::new("heap.stat", "limit")]);
            }
            if let Some(rss) = resident_bytes() {
                observer.observe(rss, &[KeyValue::new("heap.stat", "rss")]);
            }
        })
        .build();
}

/// A panic is fatal, as an uncaught exception is: record it, export what can
/// be exported within two seconds, say why on stderr, and exit non-zero.
fn install_fatal_hook() {
    static DYING: AtomicBool = AtomicBool::new(false);
    std::panic::set_hook(Box::new(|info| {
        if DYING.swap(true, Ordering::SeqCst) {
            return;
        }
        let detail = info.to_string();
        if let Some(t) = telemetry() {
            t.abnormal_exits
                .add(1, &[KeyValue::new("reason", "uncaughtException")]);
            let (tracer_provider, meter_provider) = (
                Arc::new(t.tracer_provider.clone()),
                Arc::new(t.meter_provider.clone()),
            );
            let (done, flushed) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tracer_provider.force_flush();
                let _ = meter_provider.force_flush();
                let _ = done.send(());
            });
            let _ = flushed.recv_timeout(Duration::from_secs(2));
        }
        eprintln!("[fatal] uncaughtException: {detail}");
        std::process::exit(1);
    }));
}

#[cfg(test)]
mod tests {
    use super::{
        TELEMETRY, Telemetry, register_process_start, resident_bytes, resource, sample,
        service_name, telemetry,
    };
    use opentelemetry::Key;
    use opentelemetry::metrics::MeterProvider as _;
    use opentelemetry_sdk::Resource;
    use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
    use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
    use opentelemetry_sdk::trace::SdkTracerProvider;
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::Duration;
    use tokio::time::{Instant, sleep};
    use xynolog::identity::kb_did;
    use xynolog::protocol_data::service_telemetry_telemetry;
    use xynolog::service_texts::service_telemetry_telemetry_resource_service_name;
    use xynolog::types::ServiceTelemetryTelemetrySpansItemServicesItem;

    /// The services built on this crate.
    const SERVICES: [ServiceTelemetryTelemetrySpansItemServicesItem; 3] = [
        ServiceTelemetryTelemetrySpansItemServicesItem::Gateway,
        ServiceTelemetryTelemetrySpansItemServicesItem::Dispatcher,
        ServiceTelemetryTelemetrySpansItemServicesItem::Archivist,
    ];

    /// The resource keys protocol/specs/src/service-telemetry/telemetry.json lists for `service`.
    fn listed(service: ServiceTelemetryTelemetrySpansItemServicesItem) -> BTreeSet<String> {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
        let table = service_telemetry_telemetry(&protocol)
            .expect("the telemetry table is read as its type");
        let listed: BTreeSet<String> = table
            .resource
            .into_iter()
            .filter(|row| row.services.contains(&service))
            .map(|row| row.key)
            .collect();
        assert!(
            !listed.is_empty(),
            "the telemetry table lists no resource attribute for {}: a gate that runs nothing passes on silence",
            service.as_str()
        );
        listed
    }

    fn keys(resource: &Resource) -> BTreeSet<String> {
        resource
            .iter()
            .map(|(key, _)| key.as_str().to_owned())
            .collect()
    }

    #[test]
    fn a_service_is_named_by_the_variable_unless_it_is_unset_or_empty() {
        for service in SERVICES {
            let service = service.as_str();
            let listed = service_telemetry_telemetry_resource_service_name(service);
            for (stated, named) in [
                (None, listed.as_str()),
                (Some(""), listed.as_str()),
                (Some("renamed"), "renamed"),
            ] {
                assert_eq!(
                    service_name(stated.map(str::to_owned), service),
                    named,
                    "{service}, OTEL_SERVICE_NAME {stated:?}"
                );
            }
        }
    }

    #[test]
    fn a_service_names_its_knowledge_base_and_nothing_its_table_does_not_list() {
        // What OTEL_RESOURCE_ATTRIBUTES would split or decode, a DID passes through.
        let kb = kb_did("example.org%2Cone=two,three:kb").expect("a DID holds the domain");
        for service in SERVICES {
            let resource = resource(
                service_telemetry_telemetry_resource_service_name(service.as_str()),
                "1.2.3",
                Some(kb.as_str()),
            );
            assert_eq!(keys(&resource), listed(service), "{}", service.as_str());
            assert_eq!(
                resource.get(&Key::from_static_str("xynolog.kb")),
                Some(opentelemetry::Value::from(
                    "did:web:example.org%2Cone=two,three:kb"
                )),
                "{}",
                service.as_str()
            );
        }
    }

    #[test]
    fn a_process_that_serves_no_knowledge_base_names_none_as_the_worker_does() {
        let resource = resource(
            service_telemetry_telemetry_resource_service_name("conformance-driver"),
            "1.2.3",
            None,
        );
        assert_eq!(
            keys(&resource),
            listed(ServiceTelemetryTelemetrySpansItemServicesItem::Worker)
        );
    }

    #[test]
    fn the_resident_memory_is_what_the_kernel_states_and_nothing_where_it_states_nothing() {
        let resident = resident_bytes();
        if Path::new("/proc/self/status").exists() {
            let resident = resident.expect("the kernel states what is resident");
            assert!((1_000_000..1 << 40).contains(&resident), "{resident}");
        } else {
            assert_eq!(resident, None);
        }
    }

    // ── A number sampled as a gauge ──────────────────────────────────────

    /// How long these tests' process waits between one export of metrics and
    /// the next, and so between two reads of a sampled number.
    const EVERY: Duration = Duration::from_secs(60);

    /// What the process's metrics are exported to in these tests. The first
    /// call registers the process's telemetry, as `initialize` does, over an
    /// exporter that keeps in memory what it is sent. It registers the
    /// process's start too, which is always reported: the SDK exports nothing
    /// at all where no instrument reports.
    fn exported() -> &'static InMemoryMetricExporter {
        static EXPORTED: OnceLock<InMemoryMetricExporter> = OnceLock::new();
        EXPORTED.get_or_init(|| {
            let exporter = InMemoryMetricExporter::default();
            let meter_provider = SdkMeterProvider::builder()
                .with_reader(
                    PeriodicReader::builder(exporter.clone())
                        .with_interval(EVERY)
                        .build(),
                )
                .build();
            let meter = meter_provider.meter("xynolog");
            let registered = TELEMETRY.set(Some(Telemetry {
                tracer_provider: SdkTracerProvider::builder().build(),
                abnormal_exits: meter.u64_counter("xynolog.process.abnormal_exit").build(),
                emits: meter.u64_counter("xynolog.bus.emit").build(),
                meter,
                meter_provider,
                interval: EVERY,
            }));
            assert!(
                registered.is_ok(),
                "nothing else in these tests registers the process's telemetry"
            );
            register_process_start();
            exporter
        })
    }

    /// What the gauge `name` reports when the process's metrics are exported
    /// now: the value of each of its points.
    ///
    /// Tests run at once, each sampling a gauge of its own name, and each
    /// reads the last export after its own. That export is of its gauge as
    /// its own flush found it: its sampler runs on its test's runtime, which
    /// is blocked until this answers. An export made before this was called is
    /// never read: it may hold a number that is reported no more.
    fn reported(name: &str) -> Vec<u64> {
        let exports = || {
            exported()
                .get_finished_metrics()
                .expect("what was exported is read")
        };
        let before = exports().len();
        telemetry()
            .expect("these tests' telemetry is registered")
            .meter_provider
            .force_flush()
            .expect("the metrics are exported");
        let since = exports().split_off(before);
        let now = since.last().expect("a flush exports");
        now.scope_metrics()
            .flat_map(|scope| scope.metrics())
            .filter(|metric| metric.name() == name)
            .flat_map(|metric| match metric.data() {
                AggregatedMetrics::U64(MetricData::Gauge(gauge)) => gauge
                    .data_points()
                    .map(|point| point.value())
                    .collect::<Vec<_>>(),
                other => panic!("{name} is no gauge of whole numbers: {other:?}"),
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_sampled_number_is_reported_as_last_read_and_not_at_all_where_the_last_read_answered_none()
     {
        exported();
        let name = "xynolog.test.sampled.last_read";
        const ANSWERS: [Option<u64>; 4] = [Some(3), Some(5), None, Some(8)];
        let asked = Arc::new(AtomicUsize::new(0));
        let asking = asked.clone();
        sample(name, "A test's own", move || {
            let answer = ANSWERS
                .get(asking.fetch_add(1, Ordering::SeqCst))
                .copied()
                .flatten();
            async move { answer }
        });

        // Read at once. What was read is reported at every export until it is read again.
        sleep(Duration::from_secs(1)).await;
        assert_eq!(reported(name), vec![3]);
        assert_eq!(reported(name), vec![3]);
        sleep(EVERY).await;
        assert_eq!(reported(name), vec![5]);
        // A read that answered no number: nothing is reported, and never the number read before it.
        sleep(EVERY).await;
        assert_eq!(reported(name), Vec::<u64>::new());
        sleep(EVERY).await;
        assert_eq!(reported(name), vec![8]);
        assert_eq!(asked.load(Ordering::SeqCst), ANSWERS.len());
    }

    #[tokio::test(start_paused = true)]
    async fn a_sampled_number_is_read_at_once_and_then_once_in_each_export_interval() {
        exported();
        let name = "xynolog.test.sampled.each_interval";
        let started = Instant::now();
        let reads: Arc<Mutex<Vec<Duration>>> = Arc::default();
        let reading = reads.clone();
        sample(name, "A test's own", move || {
            let mut read = reading.lock().expect("no read panicked");
            read.push(started.elapsed());
            let count = read.len() as u64;
            async move { Some(count) }
        });
        let read = || reads.lock().expect("no read panicked").len();

        sleep(Duration::from_secs(1)).await;
        assert_eq!(read(), 1);
        // Each look is a second away from a read: two timers due at one instant wake in no order a test may rely on.
        for so_far in 1..=3 {
            // Fifty seconds of the sixty have passed, and it has not been read again.
            sleep(Duration::from_secs(49)).await;
            assert_eq!(read(), so_far);
            sleep(Duration::from_secs(11)).await;
            assert_eq!(read(), so_far + 1);
        }
        assert_eq!(
            *reads.lock().expect("no read panicked"),
            [Duration::ZERO, EVERY, EVERY * 2, EVERY * 3]
        );
        assert_eq!(reported(name), vec![4]);
    }
}
