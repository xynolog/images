//! The Archivist: it keeps the knowledge base's record, as
//! protocol/contract/ARCHIVIST.md states it. It boots from the document its
//! `--config` names, signs in as its service account, refuses a gateway that
//! serves another knowledge base than its tree, makes its views what its log
//! says, and then answers its channels over the gateway's bus,
//! publishes every event it appends, and serves its HTTP surface.

#![forbid(unsafe_code)]

mod anchored;
mod archivist;
mod browse;
mod bus;
mod commands;
mod content;
mod conversations;
mod locks;
mod representations;
mod serve;
mod surface;

use archivist::Archivist;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::watch;
use xynolog::bus::reply_channels_for;
use xynolog::identity::{kb_did, kb_resource};
use xynolog::service_tables::{archivist_default_entity_types, archivist_messages};
use xynolog::service_texts::{
    archivist_messages_boot_gateway_elsewhere, archivist_messages_boot_gateway_silent,
    archivist_messages_boot_misplaced_events, archivist_messages_boot_no_project_file,
    service_environment_boot_refusals_line,
};
use xynolog::timing::TransportTiming;
use xynolog::transport::{GatewayOperations, Transport};
use xynolog::types::{ArchivistConfig, KbDid};
use xynolog_archivist_record::log::Log;
use xynolog_archivist_record::record::{Record, Unread};
use xynolog_archivist_record::{Object, kb};
use xynolog_archivist_staging::{Bounds, staging_for};
use xynolog_core::config::{self, Document};
use xynolog_http_service::{IssuerVerifier, KeyTimings};
use xynolog_http_transport::agent::AgentToken;
use xynolog_http_transport::service_account::{Credential, SecretCredential, ServiceToken};
use xynolog_http_transport::transport::{HttpTransport, HttpTransportConfig};
use xynolog_observability::telemetry;
use xynolog_service_account::service_account;

#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

const DOCUMENT: Document = Document {
    service: "archivist",
    schema: "ArchivistConfig",
};

/// When the issuer's keys are fetched to verify a caller's token.
const KEY_TIMINGS: KeyTimings = KeyTimings {
    max_age: Duration::from_secs(600),
    refetch_cooldown: Duration::from_secs(30),
    fetch_deadline: Duration::from_secs(5),
};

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
    let document: ArchivistConfig = config::read(&path, &DOCUMENT).map_err(|e| e.to_string())?;
    let (client_id, client_secret) = service_account(&DOCUMENT).map_err(|e| e.to_string())?;
    xynolog_logging::initialize(document.log_level, document.log_format);
    // What the knowledge base says of itself is read from its tree.
    let root = std::path::absolute(&document.root)
        .map_err(|e| format!("cannot tell where {} is: {e}", document.root))?;
    let committed = kb::committed(&root)?;
    let Some(domain) = committed.domain.clone() else {
        return Err(archivist_messages_boot_no_project_file());
    };
    // Events where no stream is would be in no view and in no read, and nothing else would say so.
    if let Some(file) = Log::new(&root).misplaced().map_err(|e| e.to_string())? {
        return Err(archivist_messages_boot_misplaced_events(
            &document.root,
            &file,
        ));
    }
    let kb = kb_did(&domain).map_err(|e| e.to_string())?;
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
    let outcome = runtime.block_on(serve(document, credential, root, committed, domain, kb));
    runtime.shutdown_timeout(Duration::from_secs(1));
    telemetry::shutdown(Duration::from_secs(2));
    outcome
}

async fn serve(
    document: ArchivistConfig,
    credential: SecretCredential,
    root: PathBuf,
    committed: kb::Committed,
    domain: String,
    kb: KbDid,
) -> Result<(), String> {
    telemetry::register_supervisor_restarts();
    telemetry::sample_lag();
    let http = reqwest::Client::builder()
        .build()
        .map_err(|e| format!("cannot build the HTTP client: {e}"))?;
    let timing = TransportTiming::default();
    let agent = AgentToken::sign_in(
        &document.gateway_url,
        Arc::new(ServiceToken::new(
            Credential::Secret(credential),
            http.clone(),
            &timing,
        )),
        http.clone(),
        &timing,
        None,
    )
    .await
    .map_err(|e| format!("cannot sign in: {e}"))?;
    xynolog_logging::info("Authenticated", json!({ "component": "archivist" }));
    // Nothing of the tree is touched before the gateway says it serves the knowledge base the tree is.
    confirm_gateway(agent.gateway(), &http, &timing, &root, &domain, &kb).await?;

    let staging = staging_for(
        &root,
        committed.git_sync,
        Bounds {
            flush: Duration::from_millis(document.staging.flush_ms),
            max_wait: Duration::from_millis(document.staging.max_wait_ms),
        },
    );
    staging.ready().await.map_err(|e| e.to_string())?;

    // The state volume is this knowledge base's alone: an Archivist serves one.
    let mut record = Record::new(&root, Path::new(&document.state_home));
    // The process before this one may have ended between a write and its flush.
    tokio::task::block_in_place(|| record.log.flush()).map_err(|e| e.to_string())?;
    // Nothing but its stream holds a conversation, so none is there until it is read.
    let unread =
        tokio::task::block_in_place(|| record.read_conversations()).map_err(|e| e.to_string())?;
    log_unreplayed(&unread);
    if !document.skip_rebuild {
        log_passed_over(&unread);
        xynolog_logging::info(
            "Rebuilding materialized views from the event log",
            json!({ "component": "archivist" }),
        );
        let rebuilt =
            tokio::task::block_in_place(|| record.rebuild()).map_err(|e| e.to_string())?;
        log_unreplayed(&rebuilt.unread);
        log_passed_over(&rebuilt.unread);
        xynolog_logging::info(
            "Views rebuilt",
            json!({ "component": "archivist", "views": rebuilt.views, "reaped": rebuilt.reaped.len(), "failed": rebuilt.unread.failed.len() }),
        );
    } else {
        for entry in tokio::task::block_in_place(|| record.index.load()) {
            xynolog_logging::warn(
                "Part of the storage-uri index cannot be read",
                json!({ "component": "archivist", "what": entry }),
            );
        }
    }

    let (facts, published) = tokio::sync::mpsc::unbounded_channel::<Object>();
    let port = document.port;
    let issuer = document.identity.issuer.clone();
    let archivist = Arc::new(Archivist::new(
        document,
        root,
        committed,
        record,
        staging.clone(),
        facts,
        xynolog_core::spec::spec().largest_message,
    ));

    // The vocabulary a knowledge base begins with, added as itself.
    let defaults = archivist_default_entity_types()
        .map_err(|e| format!("archivist/default-entity-types.json cannot be read: {e}"))?
        .entity_types;
    let mut seeded = 0;
    for entity_type in &defaults {
        let mut command = Object::new();
        command.insert("tag".into(), json!(entity_type));
        command.insert("_userId".into(), json!(kb));
        let added = commands::frame_add_entity_type(&archivist, &command)
            .await
            .map_err(|e| format!("cannot seed the vocabulary: {}", e.message))?;
        seeded += usize::from(added.response.changed);
    }
    xynolog_logging::info(
        "Entity types bootstrap completed",
        json!({ "component": "archivist", "added": seeded, "total": defaults.len() }),
    );

    // The stream names what this service answers, and nothing else.
    let channels: Vec<String> = bus::COMMANDS
        .iter()
        .chain(bus::READS.iter())
        .copied()
        .map(str::to_owned)
        .collect();
    let transport = HttpTransport::new(HttpTransportConfig {
        base_url: agent.gateway().to_owned(),
        token: agent.token(),
        refresher: Some(agent.clone()),
        channels,
        http: http.clone(),
        timing: timing.clone(),
        random: None,
    });
    let mut ordered = Vec::new();
    for channel in bus::COMMANDS {
        ordered.push((
            channel,
            transport.frames(channel).map_err(|e| e.to_string())?,
        ));
    }
    let mut unordered = Vec::new();
    for channel in bus::READS {
        unordered.push((
            channel,
            transport.frames(channel).map_err(|e| e.to_string())?,
        ));
    }
    let transport: Arc<dyn Transport> = Arc::new(transport);
    for (channel, frames) in ordered {
        bus::in_order(archivist.clone(), transport.clone(), channel, frames);
    }
    for (channel, frames) in unordered {
        bus::as_they_arrive(archivist.clone(), transport.clone(), channel, frames);
    }
    bus::publish_facts(archivist.clone(), transport.clone(), published);
    observe_unpublished(archivist.clone());
    xynolog_logging::info(
        "Bus pumps attached",
        json!({ "component": "archivist", "channels": bus::COMMANDS.len() + bus::READS.len(), "replies": reply_channels_for(&bus::COMMANDS).len() }),
    );

    let surface = Arc::new(surface::Surface {
        archivist: archivist.clone(),
        verifier: IssuerVerifier::new(issuer, kb_resource(&domain), KEY_TIMINGS, http),
        limits: surface::Limits::of(&xynolog_core::spec::spec().archivist)?,
        unauthorized: surface::Unauthorized::of(
            archivist_messages()
                .map_err(|e| format!("archivist/messages.json cannot be read: {e}"))?
                .unauthorized,
        )?,
    });
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    xynolog_logging::info(
        "Archivist HTTP surface ready",
        json!({ "component": "archivist", "port": port }),
    );
    xynolog_logging::info("Archivist serving", json!({ "component": "archivist" }));
    let stopping = archivist.clone();
    serve::serve(listener, surface::router(surface), async move {
        stop_signal().await;
        stopping.smelt.stop_waiting();
    })
    .await;
    xynolog_logging::info("Shutting down", json!({ "component": "archivist" }));
    staging.dispose().await;
    Ok(())
}

fn log_unreplayed(unread: &Unread) {
    for (stream, why) in &unread.failed {
        xynolog_logging::error(
            "A stream of the event log was not replayed",
            json!({ "component": "archivist", "stream": stream, "error": why }),
        );
    }
}

/// Said only when the views are rebuilt.
fn log_passed_over(unread: &Unread) {
    for note in &unread.notes {
        xynolog_logging::warn(
            "The event log holds something that is not an event",
            json!({ "component": "archivist", "what": note }),
        );
    }
}

/// The knowledge base the gateway at `gateway` serves: the `resource` of its
/// protected-resource metadata, the audience every token it admits carries.
async fn served_at(
    gateway: &str,
    http: &reqwest::Client,
    timing: &TransportTiming,
) -> Result<String, String> {
    // Its resource metadata is public: asked with no token, so the transport opens no stream.
    let asking = HttpTransport::new(HttpTransportConfig {
        base_url: gateway.to_owned(),
        token: watch::channel(None).1,
        refresher: None,
        channels: Vec::new(),
        http: http.clone(),
        timing: timing.clone(),
        random: None,
    });
    let metadata = asking.get_protected_resource_metadata().await;
    asking.close().await;
    metadata
        .map(|metadata| metadata.resource)
        .map_err(|e| archivist_messages_boot_gateway_silent(gateway, &e.to_string()))
}

/// Refuses a gateway that serves another knowledge base than the tree at
/// `root`, whose domain is `domain`: one whose resource is not the tree's, or
/// that does not say which it serves.
async fn confirm_gateway(
    gateway: &str,
    http: &reqwest::Client,
    timing: &TransportTiming,
    root: &Path,
    domain: &str,
    kb: &KbDid,
) -> Result<(), String> {
    let served = served_at(gateway, http, timing).await?;
    let tree = kb_resource(domain);
    if served != tree {
        return Err(archivist_messages_boot_gateway_elsewhere(
            gateway,
            &served,
            &root.display().to_string(),
            &tree,
            kb.as_str(),
        ));
    }
    xynolog_logging::info(
        "Gateway confirmed",
        json!({ "component": "archivist", "resource": served }),
    );
    Ok(())
}

/// `xynolog.archivist.fact_pump.depth`: events appended and not yet
/// published, when the process exports.
fn observe_unpublished(archivist: Arc<Archivist>) {
    let Some(meter) = telemetry::meter() else {
        return;
    };
    let unpublished = archivist.unpublished.clone();
    meter
        .i64_observable_gauge("xynolog.archivist.fact_pump.depth")
        .with_description("Events appended and not yet published on the bus")
        .with_callback(move |observer| observer.observe(unpublished.load(Ordering::SeqCst), &[]))
        .build();
}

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

#[cfg(test)]
mod tests {
    use super::confirm_gateway;
    use axum::Router;
    use axum::http::header;
    use axum::routing::get;
    use std::path::Path;
    use xynolog::identity::kb_did;
    use xynolog::service_texts::{
        archivist_messages_boot_gateway_elsewhere, archivist_messages_boot_gateway_silent,
    };
    use xynolog::timing::TransportTiming;
    use xynolog::types::{
        KbDid, ProtectedResourceMetadata, ProtectedResourceMetadataBearerMethodsSupportedItem,
    };

    /// The knowledge base the tests' tree is.
    fn my_kb() -> KbDid {
        kb_did("example.github.io:my-kb").expect("a DID holds the domain")
    }

    /// A gateway on a port of its own, answering what `app` routes; its origin.
    async fn gateway(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        origin
    }

    /// A gateway whose protected-resource metadata names `resource`.
    async fn gateway_serving(resource: &'static str) -> String {
        gateway(Router::new().route(
            "/.well-known/oauth-protected-resource",
            get(move || async move {
                let metadata = ProtectedResourceMetadata {
                    resource: resource.to_owned(),
                    authorization_servers: vec!["http://127.0.0.1:8080/realms/kb".to_owned()],
                    bearer_methods_supported: vec![
                        ProtectedResourceMetadataBearerMethodsSupportedItem::Header,
                    ],
                    resource_name: None,
                };
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    serde_json::to_string(&metadata).unwrap(),
                )
            }),
        ))
        .await
    }

    fn http() -> reqwest::Client {
        let _ = rustls::crypto::ring::default_provider().install_default();
        reqwest::Client::new()
    }

    #[tokio::test]
    async fn a_gateway_that_serves_the_trees_knowledge_base_is_its_gateway() {
        let origin = gateway_serving("https://example.github.io/my-kb").await;
        let confirmed = confirm_gateway(
            &origin,
            &http(),
            &TransportTiming::default(),
            Path::new("/kb"),
            "example.github.io:my-kb",
            &my_kb(),
        )
        .await;
        assert_eq!(confirmed, Ok(()));
    }

    #[tokio::test]
    async fn a_gateway_that_serves_another_knowledge_base_is_refused_naming_both() {
        let origin = gateway_serving("https://example.github.io/other-kb").await;
        let refused = confirm_gateway(
            &origin,
            &http(),
            &TransportTiming::default(),
            Path::new("/kb"),
            "example.github.io:my-kb",
            &my_kb(),
        )
        .await;
        assert_eq!(
            refused,
            Err(archivist_messages_boot_gateway_elsewhere(
                &origin,
                "https://example.github.io/other-kb",
                "/kb",
                "https://example.github.io/my-kb",
                "did:web:example.github.io:my-kb",
            ))
        );
    }

    #[tokio::test]
    async fn a_gateway_that_does_not_say_which_knowledge_base_it_serves_is_refused_saying_so() {
        let origin = gateway(Router::new()).await;
        let refused = confirm_gateway(
            &origin,
            &http(),
            &TransportTiming::default(),
            Path::new("/kb"),
            "example.github.io:my-kb",
            &my_kb(),
        )
        .await;
        let why = refused.unwrap_err();
        assert!(
            why.starts_with(&archivist_messages_boot_gateway_silent(&origin, "")),
            "{why}"
        );
    }
}
