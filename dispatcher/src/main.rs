//! The dispatcher: the knowledge base's job control plane, as
//! protocol/contract/JOBS.md states it. It boots from the document its `--config`
//! names, signs in as its service account, opens the job queue on the broker
//! within its boot deadline, and then answers the ten job channels over the
//! gateway's bus. It tells everyone how each job stands on `job:announce`,
//! wakes workers for each pending job it is delivered on `job:queued`, and
//! says that it concluded a job itself on `job:conclude`. It serves
//! `GET /health` and nothing else.

#![forbid(unsafe_code)]

use futures::StreamExt;
use opentelemetry::KeyValue;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use xynolog::bus::{Bus, payload_of, reply_channels_for};
use xynolog::channels::{
    BrowseEntityTypesRequested, BrowseTagSchemasRequested, Channel, JobQueued, Request,
};
use xynolog::errors::relayed_failure_code;
use xynolog::identity::kb_did;
use xynolog::service_texts::service_environment_boot_refusals_line;
use xynolog::timing::{ClientTiming, TransportTiming};
use xynolog::transport::Transport;
use xynolog::types::{
    BrowseEntityTypesRequest, BrowseTagSchemasRequest, Envelope, JobId, TagSchema,
};
use xynolog::types::{
    DispatcherConfig, DispatcherHealth, DispatcherHealthQueue, DispatcherHealthStatus,
};
use xynolog_core::config::{self, Document};
use xynolog_dispatcher_handlers::admission::{Refusal, Vocabulary};
use xynolog_dispatcher_handlers::handlers::{COMMANDS, Handlers, Reply};
use xynolog_dispatcher_handlers::queue::{Announcement, JobQueue, Notice, Stats};
use xynolog_dispatcher_jetstream::{JetStreamQueue, Settings};
use xynolog_http_transport::agent::AgentToken;
use xynolog_http_transport::service_account::{Credential, SecretCredential, ServiceToken};
use xynolog_http_transport::transport::{HttpTransport, HttpTransportConfig};
use xynolog_observability::telemetry;
use xynolog_service::health::{Bound, bind_health};
use xynolog_service_account::service_account;

#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

const DOCUMENT: Document = Document {
    service: "dispatcher",
    schema: "DispatcherConfig",
};

const RESTART_HINT: &str = "Exiting so the container restart policy can retry — it is normal for a dependency to be slow when every service restarts at once.";

fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    std::process::exit(match boot() {
        Ok(()) => 0,
        Err(refusal) => {
            eprintln!("{}", service_environment_boot_refusals_line(&refusal));
            1
        }
    });
}

fn boot() -> Result<(), String> {
    let path =
        config::path_from_args(std::env::args().skip(1), &DOCUMENT).map_err(|e| e.to_string())?;
    let document: DispatcherConfig = config::read(&path, &DOCUMENT).map_err(|e| e.to_string())?;
    let (client_id, client_secret) = service_account(&DOCUMENT).map_err(|e| e.to_string())?;
    let secret = |field: &str, name: &Option<String>| {
        name.as_deref()
            .map(|name| config::from_environment(field, name))
            .transpose()
            .map_err(|e| e.to_string())
    };
    let settings = Settings {
        servers: document.queue.servers.clone(),
        user: secret("/queue/userEnv", &document.queue.user_env)?,
        password: secret("/queue/passwordEnv", &document.queue.password_env)?,
        tick: Duration::from_millis(document.timing.tick_ms),
        stale_running: Duration::from_millis(document.timing.stale_running_ms),
        ack_wait: Duration::from_millis(document.timing.ack_wait_ms),
        retention: Duration::from_millis(document.timing.retention_ms),
        retention_sweep: Duration::from_millis(document.timing.retention_sweep_ms),
        progress_write_interval: Duration::from_millis(document.timing.progress_write_interval_ms),
    };
    xynolog_logging::initialize(document.log_level, document.log_format);
    let kb = kb_did(&document.kb.domain).map_err(|e| e.to_string())?;
    telemetry::initialize(
        DOCUMENT.service,
        xynolog_core::spec::version(),
        Some(kb.as_str()),
    )?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the runtime: {e}"))?;
    let credential = SecretCredential {
        issuer: document.identity.issuer.clone(),
        client_id,
        client_secret,
    };
    let outcome = runtime.block_on(serve(document, settings, credential));
    runtime.shutdown_timeout(Duration::from_secs(1));
    telemetry::shutdown(Duration::from_secs(2));
    outcome
}

async fn serve(
    document: DispatcherConfig,
    settings: Settings,
    credential: SecretCredential,
) -> Result<(), String> {
    telemetry::register_supervisor_restarts();
    telemetry::sample_lag();
    let http = reqwest::Client::builder()
        .build()
        .map_err(|e| format!("cannot build the HTTP client: {e}"))?;
    let timing = TransportTiming::default();
    let service = Arc::new(ServiceToken::new(
        Credential::Secret(credential),
        http.clone(),
        &timing,
    ));
    let agent = AgentToken::sign_in(&document.gateway_url, service, http.clone(), &timing, None)
        .await
        .map_err(|e| format!("cannot sign in: {e}"))?;
    xynolog_logging::info("Authenticated", json!({ "component": "dispatcher" }));

    let (tell, mut announcements) = tokio::sync::mpsc::unbounded_channel();
    let (notify, mut notices) = tokio::sync::mpsc::unbounded_channel();
    let deadline = Duration::from_millis(document.timing.boot_deadline_ms);
    let tick = settings.tick;
    let queue = tokio::time::timeout(deadline, JetStreamQueue::connect(settings, tell, notify))
        .await
        .map_err(|_| {
            format!(
                "Job queue did not become available within {}s. {RESTART_HINT}",
                deadline.as_millis() as f64 / 1000.0
            )
        })?
        .map_err(|e| e.to_string())?;
    let queue = Arc::new(queue);
    observe_queue_size(queue.clone(), tick);

    // The stream names what this service answers and the replies it awaits,
    // and nothing else: it is not sent every other client's replies.
    let channels: Vec<String> = COMMANDS
        .iter()
        .copied()
        .chain(reply_channels_for(&[
            BrowseEntityTypesRequested::NAME,
            BrowseTagSchemasRequested::NAME,
        ]))
        .map(str::to_owned)
        .collect();
    let transport = HttpTransport::new(HttpTransportConfig {
        base_url: agent.gateway().to_owned(),
        token: agent.token(),
        refresher: Some(agent.clone()),
        channels,
        http,
        timing,
        random: None,
    });
    let mut commands = Vec::new();
    for command in COMMANDS {
        commands.push(transport.frames(command).map_err(|e| e.to_string())?);
    }
    let transport: Arc<dyn Transport> = Arc::new(transport);
    let largest_message = xynolog_core::spec::spec().largest_message;
    let handlers = Arc::new(Handlers::new(
        queue.clone(),
        Arc::new(BusReads {
            bus: Bus::new(transport.clone(), ClientTiming::default()),
        }),
        largest_message,
    ));

    let announcer = transport.clone();
    tokio::spawn(async move {
        while let Some(Announcement { said, is_done }) = announcements.recv().await {
            let done = announce(
                announcer.as_ref(),
                Reply::announcing(&said),
                largest_message,
            )
            .await;
            let _ = is_done.send(done);
        }
    });

    let notifier = transport.clone();
    tokio::spawn(async move {
        while let Some(notice) = notices.recv().await {
            let event = match notice {
                Notice::Queued(event) => event,
                Notice::Concluded(conclusion) => {
                    send(notifier.as_ref(), Reply::concluding(&conclusion)).await;
                    continue;
                }
            };
            let sent = match payload_of(&event) {
                Ok(payload) => {
                    let job_id = payload.get("jobId").cloned();
                    notifier
                        .emit(JobQueued::NAME, payload, Envelope::default())
                        .await
                        .map_err(|error| (job_id, error))
                }
                Err(error) => Err((None, error)),
            };
            if let Err((job_id, error)) = sent {
                xynolog_logging::warn(
                    "job:queued not sent",
                    json!({ "component": "dispatcher", "jobId": job_id, "error": error.to_string() }),
                );
            }
        }
    });

    let mut frames = futures::stream::select_all(commands);
    let answerer = transport.clone();
    tokio::spawn(async move {
        while let Some(delivered) = frames.next().await {
            let frame = match delivered {
                Ok(Ok(frame)) => frame,
                Ok(Err(refusal)) => {
                    xynolog_logging::error(
                        "A frame refused",
                        json!({ "component": "dispatcher", "channel": refusal.channel, "member": refusal.member, "reason": refusal.reason.as_str() }),
                    );
                    continue;
                }
                Err(lagged) => {
                    xynolog_logging::error(
                        "Frames missed",
                        json!({ "component": "dispatcher", "missed": lagged.0 }),
                    );
                    continue;
                }
            };
            let handlers = handlers.clone();
            let transport = answerer.clone();
            // In the trace the frame arrived in, so the replies are too.
            tokio::spawn(async move {
                let trace = frame.trace.clone();
                xynolog::trace::continuing(trace.as_ref(), async {
                    for reply in handlers.handle(frame).await {
                        send(transport.as_ref(), reply).await;
                    }
                })
                .await
            });
        }
    });
    xynolog_logging::info("Dispatcher serving", json!({ "channels": COMMANDS.len() }));

    let serving = bind_health(document.port, health)
        .and_then(Bound::serve)
        .map_err(|e| format!("cannot listen on port {}: {e}", document.port))?;
    xynolog_logging::info(
        "Dispatcher HTTP surface ready",
        json!({ "port": document.port, "paths": ["/health"] }),
    );
    stop_signal().await;
    xynolog_logging::info("Shutting down", json!({ "component": "dispatcher" }));
    serving.close().await;
    Ok(())
}

/// Tell everyone how a job stands, and answer whether that is done: the
/// gateway took it, or no message of `largest` bytes can carry it.
async fn announce(transport: &dyn Transport, announcement: Reply, largest: usize) -> bool {
    let unsaid = |job_id: Option<JobId>, why: String| {
        xynolog_logging::warn(
            "A job was not announced",
            json!({ "component": "dispatcher", "jobId": job_id, "error": why }),
        );
    };
    if !announcement.fits(largest) {
        let why = format!("it is larger than the {largest} bytes a message may be");
        unsaid(announcement.job_id, why);
        return true;
    }
    let sent = transport
        .emit(
            announcement.channel,
            announcement.payload,
            Envelope::default(),
        )
        .await;
    if let Err(error) = &sent {
        unsaid(announcement.job_id, error.to_string());
    }
    sent.is_ok()
}

/// Send `reply`, or, where it cannot be, what is sent in its place.
async fn send(transport: &dyn Transport, reply: Reply) {
    let mut unsent = Some(reply);
    while let Some(mut reply) = unsent {
        let envelope = Envelope {
            correlation_id: reply.correlation_id.clone(),
            scope: None,
        };
        let payload = std::mem::take(&mut reply.payload);
        let Err(error) = transport.emit(reply.channel, payload, envelope).await else {
            return;
        };
        let why = error.to_string();
        xynolog_logging::error(
            "A reply was not sent",
            json!({
                "component": "dispatcher",
                "channel": reply.channel,
                "correlationId": reply.correlation_id,
                "jobId": reply.job_id,
                "error": why,
            }),
        );
        unsent = reply.unsent(&why);
    }
}

/// The vocabulary, read from the Archivist over the bus. A failure it answers
/// is the refusal, message and code; a failure only this side knows states no code.
struct BusReads {
    bus: Bus,
}

impl BusReads {
    /// One read of the vocabulary. A failure the Archivist answers is the
    /// refusal, with its code; one only this side knows states none.
    async fn read<R: Request>(
        &self,
        request: &R::Payload,
    ) -> Result<<R::Result as Channel>::Payload, Refusal> {
        self.bus
            .request::<R>(request, None)
            .await
            .map_err(|error| Refusal {
                message: error.to_string(),
                code: relayed_failure_code(&error.into()),
            })
    }
}

impl Vocabulary for BusReads {
    async fn entity_types(&self) -> Result<Vec<String>, Refusal> {
        let result = self
            .read::<BrowseEntityTypesRequested>(&BrowseEntityTypesRequest {})
            .await?;
        Ok(result.response.entity_types)
    }

    async fn tag_schemas(&self) -> Result<Vec<TagSchema>, Refusal> {
        let result = self
            .read::<BrowseTagSchemasRequested>(&BrowseTagSchemasRequest {})
            .await?;
        Ok(result.response.tag_schemas)
    }
}

/// `xynolog.job.queue.size`, one observation per status, when the process
/// exports. The export reads the last count, taken every tick.
fn observe_queue_size(queue: Arc<JetStreamQueue>, every: Duration) {
    let Some(meter) = telemetry::meter() else {
        return;
    };
    let latest: Arc<Mutex<Option<Stats>>> = Arc::new(Mutex::new(None));
    let observed = latest.clone();
    meter
        .u64_observable_gauge("xynolog.job.queue.size")
        .with_description("Job queue size by status")
        .with_callback(move |observer| {
            let Some(stats) = *observed.lock().unwrap_or_else(|p| p.into_inner()) else {
                return;
            };
            for (status, count) in [
                ("pending", stats.pending),
                ("running", stats.running),
                ("complete", stats.complete),
                ("failed", stats.failed),
                ("cancelled", stats.cancelled),
            ] {
                observer.observe(count, &[KeyValue::new("job.status", status)]);
            }
        })
        .build();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(every);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            match queue.stats().await {
                Ok(stats) => *latest.lock().unwrap_or_else(|p| p.into_inner()) = Some(stats),
                Err(error) => xynolog_logging::warn(
                    "Job queue not counted",
                    json!({ "component": "dispatcher", "error": error.0 }),
                ),
            }
        }
    });
}

fn health() -> serde_json::Value {
    serde_json::to_value(DispatcherHealth {
        status: DispatcherHealthStatus::Ok,
        queue: DispatcherHealthQueue::Jetstream,
    })
    .expect("the health body serializes")
}

/// SIGTERM, as a supervisor stops it, or SIGINT.
async fn stop_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut terminate) = signal(SignalKind::terminate()) else {
        let _ = tokio::signal::ctrl_c().await;
        return;
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
