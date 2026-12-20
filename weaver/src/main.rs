//! The Xynolog Weaver: it keeps a graph database in step with the knowledge
//! base's record, as protocol/contract/WEAVER.md states it.
//!
//! It is started with the path of its configuration document (`--config`),
//! its own account at the issuer (`XYNOLOG_OIDC_CLIENT_ID` and
//! `XYNOLOG_OIDC_CLIENT_SECRET`), and the variable its document names for
//! its graph database's password, where the database takes one. Everything it
//! is started with is read before anything is dialled, so a Weaver that
//! cannot start says so while an operator is watching it boot: one refusal on
//! stderr, and status 1. Once it has started, everything it writes is its
//! log, on stdout.
//!
//! It starts in the order WEAVER.md § Boot states: it signs in, asks the
//! knowledge base which it is on a stream that names no command, connects to
//! its graph database, follows the record, and opens its health port. Told to
//! stop, at any point of that or after it, it gives up what it was waiting
//! for, closes what it opened, and exits with status 0.

#![forbid(unsafe_code)]

use serde_json::json;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use xynolog::bus::Bus;
use xynolog::identity::kb_did;
use xynolog::service_texts::{
    service_environment_boot_refusals_line, worker_messages_boot_cannot_listen,
};
use xynolog::timing::{ClientTiming, TransportTiming};
use xynolog::transport::Transport;
use xynolog::types::{GraphConfig, WeaverConfig, WeaverHealth};
use xynolog_core::config::{self, Document};
use xynolog_graph::store::GraphReader;
use xynolog_graph_drivers::factory::{GraphStoreDriver, create_graph_database};
use xynolog_http_transport::agent::AgentToken;
use xynolog_http_transport::service_account::{Credential, SecretCredential, ServiceToken};
use xynolog_observability::telemetry;
use xynolog_service::archivist::Archivist;
use xynolog_service::connect::connected;
use xynolog_service::follower::Cursors;
use xynolog_service::health::bind_health;
use xynolog_service::knowledge_base::{confirmed, confirming_channels, log_confirmed};
use xynolog_service::stopping::told_to_stop;
use xynolog_service::stream;
use xynolog_service_account::service_account;
use xynolog_weaver_follow::weaver::{Parts, Weaver, channels};

// jemalloc, whose count of what is in use the heap gauge reads.
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

const DOCUMENT: Document = Document {
    service: "weaver",
    schema: "WeaverConfig",
};

/// Everything the Weaver is started with, read and refused before anything
/// is dialled.
struct Started {
    document: WeaverConfig,
    credential: SecretCredential,
    /// The store of its graph database, not yet connected.
    graph: GraphStoreDriver,
    /// The kind of graph database the document names, as the wire spells it.
    graph_kind: &'static str,
}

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

/// Read what the Weaver is started with, in the order its refusals are
/// settled: the document, the account, the graph database's password.
fn started() -> Result<Started, String> {
    let path =
        config::path_from_args(std::env::args().skip(1), &DOCUMENT).map_err(|e| e.to_string())?;
    let document: WeaverConfig = config::read(&path, &DOCUMENT).map_err(|e| e.to_string())?;
    let (graph_kind, password_env) = match &document.graph {
        GraphConfig::Neo4jGraphConfig(neo4j) => (neo4j.r#type.as_str(), Some(&neo4j.password_env)),
        GraphConfig::JanusGraphConfig(janusgraph) => (janusgraph.r#type.as_str(), None),
        GraphConfig::MemoryGraphConfig(_) => {
            return Err("graph.type is memory: a graph held in the weaver's own memory could not be shared with a reader of the graph".to_owned());
        }
    };
    let (client_id, client_secret) = service_account(&DOCUMENT).map_err(|e| e.to_string())?;
    let password = password_env
        .map(|name| config::from_environment("/graph/passwordEnv", name))
        .transpose()
        .map_err(|e| e.to_string())?;
    let graph =
        create_graph_database(&document.graph, password.as_deref()).map_err(|e| e.to_string())?;
    Ok(Started {
        credential: SecretCredential {
            issuer: document.identity.issuer.clone(),
            client_id,
            client_secret,
        },
        document,
        graph,
        graph_kind,
    })
}

fn boot() -> Result<(), String> {
    let started = started()?;
    xynolog_logging::initialize(started.document.log_level, started.document.log_format);
    let kb = kb_did(&started.document.kb.domain).map_err(|e| e.to_string())?;
    telemetry::initialize(
        DOCUMENT.service,
        xynolog_core::spec::version(),
        Some(kb.as_str()),
    )?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the runtime: {e}"))?;
    let outcome = runtime.block_on(serve(started));
    runtime.shutdown_timeout(Duration::from_secs(1));
    telemetry::shutdown(Duration::from_secs(2));
    outcome
}

fn shutting_down() {
    xynolog_logging::info("Shutting down", json!({}));
}

/// Start, follow the record, and serve the Weaver's health until the process
/// is told to stop.
async fn serve(started: Started) -> Result<(), String> {
    let stopping = told_to_stop().map_err(|e| e.to_string())?;
    telemetry::register_supervisor_restarts();
    telemetry::sample_lag();

    let Started {
        document,
        credential,
        graph,
        graph_kind,
    } = started;
    let kb = kb_did(&document.kb.domain).map_err(|e| e.to_string())?;
    let http = reqwest::Client::builder()
        .build()
        .map_err(|e| format!("cannot build the HTTP client: {e}"))?;
    let timing = TransportTiming::default();
    let client_timing = ClientTiming::default();

    // The agent and the Archivist's client hold the account's one token.
    let account = Arc::new(ServiceToken::new(
        Credential::Secret(credential),
        http.clone(),
        &timing,
    ));
    let archivist = Archivist::new(
        DOCUMENT.service,
        &document.archivist.host,
        document.archivist.port,
        account.clone(),
    )
    .map_err(|e| format!("cannot build the Archivist's client: {e}"))?;

    let signing_in =
        AgentToken::sign_in(&document.gateway_url, account, http.clone(), &timing, None);
    let Some(signed_in) = stopping.run_until_cancelled(signing_in).await else {
        shutting_down();
        return Ok(());
    };
    let agent = signed_in.map_err(|e| format!("cannot sign in: {e}"))?;
    xynolog_logging::info("Agent ready", json!({ "did": agent.did().to_string() }));

    // The graph is not reached before the knowledge base says it is the one the document names.
    let asking = stream::naming(confirming_channels(), &agent, &http, &timing);
    let bus = Bus::new(asking.clone() as Arc<dyn Transport>, client_timing);
    let answered = stopping
        .run_until_cancelled(confirmed(&bus, &document.kb.domain, &stopping))
        .await;
    asking.close().await;
    let Some(true) = answered.transpose().map_err(|e| e.to_string())? else {
        shutting_down();
        return Ok(());
    };
    log_confirmed(&document.kb.domain, agent.did().as_ref());

    let Some(reached) = stopping
        .run_until_cancelled(connected("graph database", graph.connect()))
        .await
    else {
        shutting_down();
        return Ok(());
    };
    reached
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("cannot connect to the graph database: {e}"))?;
    xynolog_logging::info("Graph database ready", json!({ "type": graph_kind }));

    let graph = Arc::new(graph);
    let following = stream::naming(channels(), &agent, &http, &timing);
    let weaver = Weaver::start(Parts {
        graph: graph.clone(),
        archivist: Arc::new(archivist),
        transport: following.clone() as Arc<dyn Transport>,
        timing: client_timing,
        cursors: Cursors::new(PathBuf::from(&document.cursors_path.0)),
    });
    xynolog_logging::info("Following the record", json!({}));

    let served = serve_health(document.port, weaver.health(kb), &stopping).await;
    weaver.close().await;
    following.close().await;
    let let_go = graph
        .disconnect()
        .await
        .map_err(|e| format!("cannot disconnect from the graph database: {e}"));
    served.and(let_go)
}

/// Answer for the Weaver's health at `port` until the process is told to
/// stop.
async fn serve_health(
    port: u16,
    health: impl Fn() -> WeaverHealth + Send + Sync + 'static,
    stopping: &CancellationToken,
) -> Result<(), String> {
    let cannot_listen =
        |e: io::Error| worker_messages_boot_cannot_listen(&port.to_string(), &e.to_string());
    let serving = bind_health(port, move || {
        serde_json::to_value(health()).expect("a health reply is written")
    })
    .and_then(|bound| bound.serve())
    .map_err(cannot_listen)?;
    xynolog_logging::info("Health endpoint ready", json!({ "port": port }));

    stopping.cancelled().await;
    shutting_down();
    serving.close().await;
    Ok(())
}
