//! The Xynolog Librarian: it answers what a knowledge base is asked that
//! needs its graph, its vector index or a model, as
//! protocol/contract/LIBRARIAN.md states it.
//!
//! It is started with the path of its configuration document (`--config`),
//! its own account at the issuer (`XYNOLOG_OIDC_CLIENT_ID` and
//! `XYNOLOG_OIDC_CLIENT_SECRET`), and each variable its document names for a
//! secret. Everything it is started with is read before anything is dialled,
//! so a Librarian that cannot start says so while an operator is watching it
//! boot: one refusal on stderr, and status 1. Once it has started, everything
//! it writes is its log, on stdout.
//!
//! It starts in the order LIBRARIAN.md § Boot states: it asks whether its
//! two models hold a reply to a schema, signs in, asks the knowledge base
//! which it is on a stream that names no request, reaches its graph database
//! and then its vector index, takes requests, and opens its health port. Told to stop, at any point of that or after it, it gives up
//! what it was waiting for, closes what it opened, and exits with status 0.

#![forbid(unsafe_code)]

use serde_json::json;
use std::env::{self, VarError};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use xynolog::bus::Bus;
use xynolog::errors::TransportError;
use xynolog::identity::kb_did;
use xynolog::service_texts::{
    librarian_messages_boot_api_key_unnamed, librarian_messages_boot_catalogue_refused,
    librarian_messages_boot_graph_in_memory, librarian_messages_boot_provider_unmade,
    librarian_messages_boot_secret_unset, librarian_messages_boot_service_account_unset,
    librarian_messages_boot_settle_too_long, librarian_messages_boot_vectors_in_memory,
    service_environment_boot_refusals_line, worker_messages_boot_cannot_listen,
};
use xynolog::timing::{ClientTiming, HELD_JOB_STALL, TransportTiming};
use xynolog::transport::{ContentTransport, Transport};
use xynolog::types::{
    AnchoredTextAnswer, ConnectionState, EmbeddingConfig, GraphConfig, KbDid, LibrarianConfig,
    LibrarianEngineConfig, LibrarianHealth, LibrarianHealthActorsItem, ResourceId, VectorsConfig,
};
use xynolog_core::config::{self, Document};
use xynolog_graph::store::GraphReader;
use xynolog_graph_drivers::factory::{GraphReaderDriver, create_graph_reader};
use xynolog_http_transport::agent::AgentToken;
use xynolog_http_transport::content::HttpContentTransport;
use xynolog_http_transport::service_account::{Credential, SecretCredential, ServiceToken};
use xynolog_inference_drivers::factory::{FactoryError, InferenceDriver, create_inference_client};
use xynolog_librarian_answers::asked::LastAsked;
use xynolog_librarian_answers::knowledge_graph::LONGEST_WAIT;
use xynolog_librarian_answers::librarian::{Librarian, Parts, channels};
use xynolog_librarian_answers::progress::{SmeltProgress, WeaveProgress};
use xynolog_librarian_answers::reads::AnchoredText;
use xynolog_librarian_answers::schemas::both_hold_to_a_schema;
use xynolog_observability::telemetry;
use xynolog_service::archivist::Archivist;
use xynolog_service::connect::connected;
use xynolog_service::health::{Serving, bind_health};
use xynolog_service::knowledge_base::{confirmed, confirming_channels, log_confirmed};
use xynolog_service::stopping::told_to_stop;
use xynolog_service::stream;
use xynolog_vectors_drivers::factory::{
    EmbeddingDriver, create_embedding_provider, create_vector_reader,
};

// jemalloc, whose count of what is in use the heap gauge reads.
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

const DOCUMENT: Document = Document {
    service: "librarian",
    schema: "LibrarianConfig",
};

/// Everything the Librarian is started with, read and refused before
/// anything is dialled.
struct Started {
    document: LibrarianConfig,
    credential: SecretCredential,
    /// The reader of its graph database, not yet connected.
    graph: GraphReaderDriver,
    /// The kinds of store the document names, as the wire spells them.
    graph_kind: &'static str,
    index_kind: &'static str,
    /// The token its vector index takes.
    token: String,
    embedding: EmbeddingDriver,
    matcher: InferenceDriver,
    gatherer: InferenceDriver,
}

/// The anchored texts of the gateway a Librarian's stream is at.
struct AtTheGateway(HttpContentTransport);

impl AnchoredText for AtTheGateway {
    async fn ask(&self, resource_id: &ResourceId) -> Result<AnchoredTextAnswer, TransportError> {
        self.0.get_anchored_text(resource_id).await
    }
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

/// What a variable is set to: nothing is not a value.
fn set_to(read: Result<String, VarError>) -> Option<String> {
    read.ok().filter(|value| !value.is_empty())
}

/// One half of the account the Librarian signs in as.
fn of_account(name: &str, read: Result<String, VarError>) -> Result<String, String> {
    set_to(read).ok_or_else(|| librarian_messages_boot_service_account_unset(name))
}

/// The secret in the variable the document's `member` names.
fn secret(member: &str, name: &str) -> Result<String, String> {
    set_to(env::var(name)).ok_or_else(|| librarian_messages_boot_secret_unset(member))
}

/// The client of `actor`'s engine, as its part of the document states it.
fn client_of(
    actor: LibrarianHealthActorsItem,
    stated: &LibrarianEngineConfig,
    catalogue: &Path,
) -> Result<InferenceDriver, String> {
    let actor = actor.as_str();
    let api_key = stated
        .api_key_env
        .as_ref()
        .map(|name| secret(&format!("{actor}.apiKeyEnv"), name))
        .transpose()?;
    create_inference_client(
        &stated.engine,
        &stated.base_url,
        api_key.as_deref(),
        catalogue,
    )
    .map_err(|refused| {
        let provider = stated.engine.provider.as_str();
        let why = xynolog_logging::chain(&refused);
        match refused {
            FactoryError::KeyRequired(_) => {
                librarian_messages_boot_api_key_unnamed(actor, provider, &why)
            }
            FactoryError::CatalogueRequired { .. } => librarian_messages_boot_catalogue_refused(
                &catalogue.display().to_string(),
                actor,
                &why,
            ),
            FactoryError::FeatureOff(_)
            | FactoryError::NotMade(_)
            | FactoryError::Unready { .. } => {
                librarian_messages_boot_provider_unmade(actor, provider, &why)
            }
        }
    })
}

/// Read what the Librarian is started with, in the order its refusals are
/// settled: the document, the account, the graph database's password, the
/// embedding provider's key, the vector index's token, the Matcher's key and
/// the Gatherer's.
fn started() -> Result<Started, String> {
    let path = config::path_from_args(env::args().skip(1), &DOCUMENT).map_err(|e| e.to_string())?;
    let document: LibrarianConfig = config::read(&path, &DOCUMENT).map_err(|e| e.to_string())?;
    let (graph_kind, password_env) = match &document.graph {
        GraphConfig::Neo4jGraphConfig(neo4j) => (neo4j.r#type.as_str(), Some(&neo4j.password_env)),
        GraphConfig::JanusGraphConfig(janusgraph) => (janusgraph.r#type.as_str(), None),
        GraphConfig::MemoryGraphConfig(_) => return Err(librarian_messages_boot_graph_in_memory()),
    };
    let VectorsConfig::QdrantVectorsConfig(qdrant) = &document.vectors else {
        return Err(librarian_messages_boot_vectors_in_memory());
    };
    // Whoever holds a job and asks for a gather is answered before the job is called stalled.
    let settle_within = Duration::from_millis(document.gather.settle_timeout_ms);
    if settle_within.saturating_add(LONGEST_WAIT) >= HELD_JOB_STALL {
        return Err(librarian_messages_boot_settle_too_long(
            &(HELD_JOB_STALL - LONGEST_WAIT).as_millis().to_string(),
            &LONGEST_WAIT.as_millis().to_string(),
            &HELD_JOB_STALL.as_millis().to_string(),
        ));
    }

    let credential = SecretCredential {
        issuer: document.identity.issuer.clone(),
        client_id: of_account(
            xynolog::service_environment::XYNOLOG_OIDC_CLIENT_ID,
            env::var(xynolog::service_environment::XYNOLOG_OIDC_CLIENT_ID),
        )?,
        client_secret: of_account(
            xynolog::service_environment::XYNOLOG_OIDC_CLIENT_SECRET,
            env::var(xynolog::service_environment::XYNOLOG_OIDC_CLIENT_SECRET),
        )?,
    };
    let password = password_env
        .map(|name| secret("graph.passwordEnv", name))
        .transpose()?;
    let graph =
        create_graph_reader(&document.graph, password.as_deref()).map_err(|e| e.to_string())?;
    let key = match &document.embedding {
        EmbeddingConfig::VoyageEmbeddingConfig(voyage) => {
            Some(secret("embedding.apiKeyEnv", &voyage.api_key_env)?)
        }
        EmbeddingConfig::OllamaEmbeddingConfig(_) => None,
    };
    let embedding = create_embedding_provider(&document.embedding, key.as_deref())
        .map_err(|e| e.to_string())?;
    let token = secret("vectors.tokenEnv", &qdrant.token_env)?;
    let index_kind = qdrant.r#type.as_str();
    let catalogue = Path::new(&document.model_catalogue);
    let matcher = client_of(
        LibrarianHealthActorsItem::Matcher,
        &document.matcher,
        catalogue,
    )?;
    let gatherer = client_of(
        LibrarianHealthActorsItem::Gatherer,
        &document.gatherer,
        catalogue,
    )?;
    Ok(Started {
        credential,
        graph,
        graph_kind,
        index_kind,
        token,
        embedding,
        matcher,
        gatherer,
        document,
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
    let outcome = runtime.block_on(serve(started, kb));
    runtime.shutdown_timeout(Duration::from_secs(1));
    telemetry::shutdown(Duration::from_secs(2));
    outcome
}

fn shutting_down() {
    xynolog_logging::info("Shutting down", json!({}));
}

/// Start, take requests, and answer for the Librarian's health until the
/// process is told to stop.
async fn serve(started: Started, kb: KbDid) -> Result<(), String> {
    let stopping = told_to_stop().map_err(|e| e.to_string())?;
    telemetry::register_supervisor_restarts();
    telemetry::sample_lag();

    let Started {
        document,
        credential,
        graph,
        graph_kind,
        index_kind,
        token,
        embedding,
        matcher,
        gatherer,
    } = started;
    let asking = both_hold_to_a_schema(&matcher, &gatherer);
    let Some(held) = stopping.run_until_cancelled(asking).await else {
        shutting_down();
        return Ok(());
    };
    held?;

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
    let content = Archivist::new(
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

    // Neither store is reached before the knowledge base says it is the one the document names.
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

    let reaching = create_vector_reader(&document.vectors, &kb, Some(&token));
    let Some(reached) = stopping
        .run_until_cancelled(connected("vector index", reaching))
        .await
    else {
        shutting_down();
        return Ok(());
    };
    let vectors = reached
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("cannot connect to the vector index: {e}"))?;
    xynolog_logging::info("Vector index ready", json!({ "type": index_kind }));

    let graph = Arc::new(graph);
    let named = channels();
    let taking = json!({ "channels": named.len() });
    let transport = stream::naming(named, &agent, &http, &timing);
    let librarian = Librarian::start(Parts {
        graph: graph.clone(),
        vectors,
        embedding,
        matcher,
        gatherer,
        content,
        anchored: AtTheGateway(HttpContentTransport::new(&transport)),
        weave: Arc::new(WeaveProgress::new()),
        smelt: Arc::new(SmeltProgress::new()),
        transport: transport.clone() as Arc<dyn Transport>,
        timing: client_timing,
        settle_within: Duration::from_millis(document.gather.settle_timeout_ms),
        semantic_floor: document.search.semantic_floor,
    })
    .await;

    // No request reaches a Librarian whose stream is not open: its health says it is answering once it is.
    let mut state = transport.state();
    let opening = state.wait_for(|state| *state == ConnectionState::Open);
    let health = match stopping.run_until_cancelled(opening).await {
        Some(opened) => {
            opened.expect("the transport is held");
            xynolog_logging::info("Taking requests", taking);
            answering_for_health(document.port, kb, transport.state(), librarian.last_asked())
                .map(Some)
        }
        None => Ok(None),
    };
    if let Ok(Some(_)) = &health {
        stopping.cancelled().await;
    }
    if stopping.is_cancelled() {
        shutting_down();
    }

    librarian.close().await;
    transport.close().await;
    let health = match health {
        Ok(Some(serving)) => {
            serving.close().await;
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(refused) => Err(refused),
    };
    let let_go = graph
        .disconnect()
        .await
        .map_err(|e| format!("cannot disconnect from the graph database: {e}"));
    health.and(let_go)
}

/// Answer at `port` that the Librarian of `kb` is up, with its two actors,
/// the state its stream is in, and how the last thing it asked of each of
/// its stores and its models ended. Nothing is asked to answer it.
fn answering_for_health(
    port: u16,
    kb: KbDid,
    stream: watch::Receiver<ConnectionState>,
    last: Arc<LastAsked>,
) -> Result<Serving, String> {
    let health = move || {
        let actors = vec![
            LibrarianHealthActorsItem::Matcher,
            LibrarianHealthActorsItem::Gatherer,
        ];
        let stream = *stream.borrow();
        let health = LibrarianHealth::new(kb.clone(), actors, stream, last.stores(), last.models());
        serde_json::to_value(health).expect("a health reply is written")
    };
    let cannot_listen =
        |e: io::Error| worker_messages_boot_cannot_listen(&port.to_string(), &e.to_string());
    let serving = bind_health(port, health)
        .and_then(|bound| bound.serve())
        .map_err(cannot_listen)?;
    xynolog_logging::info("Health endpoint ready", json!({ "port": port }));
    Ok(serving)
}
