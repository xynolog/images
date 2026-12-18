//! The Xynolog Smelter: it indexes the knowledge base's text and derives its
//! anchored text, as protocol/contract/SMELTER.md states it.
//!
//! It is started with the path of its configuration document (`--config`),
//! its own account at the issuer (`XYNOLOG_OIDC_CLIENT_ID` and
//! `XYNOLOG_OIDC_CLIENT_SECRET`), and the variables its document names for
//! its index's token and its embedding provider's key, where the provider
//! takes one. Everything it is started with is read before anything is
//! dialled, so a Smelter that cannot start says so while an operator is
//! watching it boot: one refusal on stderr, and status 1. Once it has
//! started, everything it writes is its log, on stdout.
//!
//! It starts in the order SMELTER.md § Boot states: it signs in, asks the
//! knowledge base which it is on a stream that names no command, reaches its
//! vector index, which asks its provider how wide a vector is where the index
//! has to be made, holds the index to what it makes one by and forgets its
//! cursors where it made it again, follows the record, and opens its health
//! port. Told to stop, it stops following, writes its cursors, and exits
//! with status 0.

#![forbid(unsafe_code)]

use serde_json::json;
use std::collections::BTreeMap;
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
use xynolog::types::{EmbeddingConfig, SmelterConfig, SmelterHealthIndex, VectorsConfig};
use xynolog_core::config::{self, Document};
use xynolog_http_transport::agent::AgentToken;
use xynolog_http_transport::service_account::{Credential, SecretCredential, ServiceToken};
use xynolog_http_transport::transport::{HttpTransport, HttpTransportConfig};
use xynolog_observability::telemetry;
use xynolog_service::archivist::Archivist;
use xynolog_service::connect::connected;
use xynolog_service::follower::Cursors;
use xynolog_service::health::bind_health;
use xynolog_service::knowledge_base::{confirmed, confirming_channels, log_confirmed};
use xynolog_smelter_extraction::extraction::PdfExtractor;
use xynolog_smelter_follow::anchored::{self, AnchoredTextStore};
use xynolog_smelter_follow::chunking::Chunking;
use xynolog_smelter_follow::index_stamp::{hold_to, stamp_of};
use xynolog_smelter_follow::smelter::{Kit, Parts, Smelter, channels, points_held};
use xynolog_smelter_pdfium::PdfiumReader;
use xynolog_smelter_tesseract::TesseractEngine;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::Dimensions;
use xynolog_vectors_drivers::factory::{
    EmbeddingDriver, VectorStoreDriver, create_embedding_provider, create_vector_store,
};

// jemalloc, whose count of what is in use the heap gauge reads.
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

const DOCUMENT: Document = Document {
    service: "smelter",
    schema: "SmelterConfig",
};

/// What a Smelter is made of: the drivers its document names, the
/// Archivist it reads from and keeps anchored text at, and PDFium and
/// Tesseract.
struct Drivers;

impl Kit for Drivers {
    type Index = VectorStoreDriver;
    type Provider = EmbeddingDriver;
    type Archivist = Archivist<Arc<ServiceToken>>;
    type Anchored = AnchoredTextStore<Arc<ServiceToken>>;
    type Reader = PdfiumReader;
    type Engine = TesseractEngine;
}

/// Everything the Smelter is started with, read and refused before anything
/// is dialled.
struct Started {
    document: SmelterConfig,
    client_id: String,
    client_secret: String,
    provider: Arc<EmbeddingDriver>,
    /// The kind of index the document names, as the wire spells it.
    index_kind: &'static str,
    token: String,
    chunking: Chunking,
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

/// Read what the Smelter is started with, in the order its refusals are
/// settled: the document, the account, the provider's key, the index's
/// token.
fn started() -> Result<Started, String> {
    let path =
        config::path_from_args(std::env::args().skip(1), &DOCUMENT).map_err(|e| e.to_string())?;
    let document: SmelterConfig = config::read_held(&path, &DOCUMENT).map_err(|e| e.to_string())?;
    let VectorsConfig::QdrantVectorsConfig(qdrant) = &document.vectors else {
        return Err("vectors.type is memory: an index held in the smelter's own memory could not be searched by anything else".to_owned());
    };
    let chunking = Chunking::new(document.chunking.chunk_size, document.chunking.overlap)
        .map_err(|e| e.to_string())?;
    let (client_id, client_secret) =
        config::service_account(&DOCUMENT).map_err(|e| e.to_string())?;
    let key = match &document.embedding {
        EmbeddingConfig::VoyageEmbeddingConfig(voyage) => Some(
            config::from_environment("/embedding/apiKeyEnv", &voyage.api_key_env)
                .map_err(|e| e.to_string())?,
        ),
        EmbeddingConfig::OllamaEmbeddingConfig(_) => None,
    };
    let token = config::from_environment("/vectors/tokenEnv", &qdrant.token_env)
        .map_err(|e| e.to_string())?;
    let provider = create_embedding_provider(&document.embedding, key.as_deref())
        .map_err(|e| e.to_string())?;
    let index_kind = qdrant.r#type.as_str();
    Ok(Started {
        document,
        client_id,
        client_secret,
        provider: Arc::new(provider),
        index_kind,
        token,
        chunking,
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

/// The service account the document's issuer knows the Smelter by.
fn account(started: &Started, http: &reqwest::Client, timing: &TransportTiming) -> ServiceToken {
    let credential = SecretCredential {
        issuer: started.document.identity.issuer.clone(),
        client_id: started.client_id.clone(),
        client_secret: started.client_secret.clone(),
    };
    ServiceToken::new(Credential::Secret(credential), http.clone(), timing)
}

/// A stream at the gateway that names `channels`, as the agent.
fn stream(
    agent: &Arc<AgentToken>,
    channels: Vec<&'static str>,
    http: &reqwest::Client,
    timing: &TransportTiming,
) -> Arc<HttpTransport> {
    Arc::new(HttpTransport::new(HttpTransportConfig {
        base_url: agent.gateway().to_owned(),
        token: agent.token(),
        refresher: Some(agent.clone()),
        channels: channels.into_iter().map(str::to_owned).collect(),
        http: http.clone(),
        timing: timing.clone(),
        random: None,
    }))
}

async fn serve(started: Started) -> Result<(), String> {
    let stopping = CancellationToken::new();
    tokio::spawn({
        let stopping = stopping.clone();
        async move {
            stop_signal().await;
            stopping.cancel();
        }
    });
    telemetry::register_supervisor_restarts();
    telemetry::sample_lag();

    let document = &started.document;
    let kb = kb_did(&document.kb.domain).map_err(|e| e.to_string())?;
    let http = reqwest::Client::builder()
        .build()
        .map_err(|e| format!("cannot build the HTTP client: {e}"))?;
    let timing = TransportTiming::default();
    let client_timing = ClientTiming::default();

    // The anchored text's stamp is read from what is installed: a Smelter with no PDFium or no OCR engine to ask
    // says so here, before it follows anything.
    let reader = PdfiumReader::new().map_err(|e| e.to_string())?;
    let engine = TesseractEngine::new().await.map_err(|e| e.to_string())?;
    let extractor = PdfExtractor::new(reader, engine);
    let anchored_stamp = anchored::stamp_of(&extractor);

    // The agent keeps its own account's token; the Archivist's clients share another of the same account.
    let agent = AgentToken::sign_in(
        &document.gateway_url,
        account(&started, &http, &timing),
        http.clone(),
        &timing,
        None,
    )
    .await
    .map_err(|e| format!("cannot sign in: {e}"))?;
    xynolog_logging::info("Agent ready", json!({ "did": agent.did().to_string() }));

    // Nothing kept for the knowledge base is touched before it says it is the one the document names.
    let asking = stream(&agent, confirming_channels(), &http, &timing);
    let answered = confirmed(
        &Bus::new(asking.clone() as Arc<dyn Transport>, client_timing),
        &document.kb.domain,
        &stopping,
    )
    .await;
    asking.close().await;
    if !answered.map_err(|e| e.to_string())? {
        xynolog_logging::info("Shutting down", json!({}));
        return Ok(());
    }
    log_confirmed(&document.kb.domain, agent.did().as_ref());

    let stamp = stamp_of(&document.embedding, &document.chunking);
    let provider = started.provider.clone();
    let dimensions: Dimensions = Arc::new(move || {
        let provider = provider.clone();
        Box::pin(async move { provider.dimensions().await })
    });
    let (index, made_anew) = connected("vector index and the embedding provider", async {
        let index = create_vector_store(&document.vectors, &kb, Some(&started.token), dimensions)
            .await
            .map_err(|e| e.to_string())?;
        let made_anew = hold_to(&index, &stamp).await.map_err(|e| e.to_string())?;
        Ok::<_, String>((index, made_anew))
    })
    .await
    .map_err(|e| e.to_string())??;
    let index = Arc::new(index);
    xynolog_logging::info("Vector index ready", json!({ "type": started.index_kind }));

    let cursors = Cursors::new(PathBuf::from(&document.cursors_path.0));
    if made_anew {
        // An index made anew holds nothing the cursors say was taken: every resource is started by a reconcile.
        cursors.keep(&BTreeMap::new()).map_err(|e| {
            format!(
                "cannot forget the cursors at {}: {e}",
                document.cursors_path.0
            )
        })?;
        xynolog_logging::info(
            "The index was made anew: the cursors are forgotten, and every resource is started by a reconcile",
            json!({}),
        );
    }

    let account = Arc::new(account(&started, &http, &timing));
    let archivist = Archivist::new(
        DOCUMENT.service,
        &document.archivist.host,
        document.archivist.port,
        account.clone(),
    )
    .map_err(|e| format!("cannot build the Archivist's client: {e}"))?;
    let anchored = AnchoredTextStore::new(
        DOCUMENT.service,
        &document.archivist.host,
        document.archivist.port,
        account,
        anchored_stamp,
    )
    .map_err(|e| e.to_string())?;
    let following = stream(&agent, channels(), &http, &timing);
    let smelter = Smelter::start(Parts::<Drivers> {
        index: index.clone(),
        provider: started.provider.clone(),
        archivist: Arc::new(archivist),
        anchored,
        extractor,
        transport: following.clone() as Arc<dyn Transport>,
        timing: client_timing,
        cursors,
        chunking: started.chunking,
        pdfs_at_once: usize::try_from(document.pdfs_at_once).map_err(|_| {
            format!(
                "pdfsAtOnce is {}, more than this machine counts",
                document.pdfs_at_once
            )
        })?,
    });
    xynolog_logging::info("Following the record", json!({}));

    let health = smelter.health(kb.clone(), SmelterHealthIndex { stamp, made_anew });
    let bound = bind_health(document.port, move || {
        serde_json::to_value(health()).expect("a health reply is written")
    })
    .map_err(|e| worker_messages_boot_cannot_listen(&document.port.to_string(), &e.to_string()))?;
    let serving = bound.serve().map_err(|e| {
        worker_messages_boot_cannot_listen(&document.port.to_string(), &e.to_string())
    })?;
    xynolog_logging::info("Health endpoint ready", json!({ "port": document.port }));

    telemetry::sample(
        "xynolog.vector.index.size",
        "Points the vector index holds, of resources and of annotations together",
        move || {
            let index = index.clone();
            async move { points_held(index.as_ref()).await }
        },
    );

    stopping.cancelled().await;
    xynolog_logging::info("Shutting down", json!({}));
    serving.close().await;
    smelter.close().await;
    following.close().await;
    Ok(())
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
