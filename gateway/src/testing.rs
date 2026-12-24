//! The gateway its own tests serve requests with.

use crate::app::App;
use crate::archivist::Archivist;
use crate::composition::compose;
use crate::limits::limits;
use crate::rates::EmitRates;
use crate::refusals::Refusals;
use crate::signal::SignalPlane;
use crate::tokens::KeyRing;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;
use xynolog::identity::kb_resource;
use xynolog_http_service::{IssuerVerifier, KeyTimings};
use xynolog_http_transport::service_account::{Credential, SecretCredential};

pub const DOMAIN: &str = "example.org";
/// The port nothing listens on: a connection to it is refused at once.
const CLOSED: u16 = 1;

/// The gateway of the knowledge base at `DOMAIN`, over `plane`. Its issuer
/// and its Archivist take no connection.
pub async fn app(plane: Arc<dyn SignalPlane>) -> Arc<App> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::new();
    let issuer = format!("http://127.0.0.1:{CLOSED}");
    Arc::new(App {
        config: serde_json::from_value(json!({
            "kb": { "name": "A knowledge base", "domain": DOMAIN },
            "port": 4000,
            "publicUrl": "http://localhost:4000",
            "identity": { "issuer": issuer, "subjectClaim": "sub" },
            "archivist": { "host": "127.0.0.1", "port": CLOSED },
            "signal": { "type": "in-process" },
            "logLevel": "error",
            "logFormat": "json",
            "capacity": { "queuedBytes": 1_000_000, "connections": 10 },
        }))
        .expect("a GatewayConfig"),
        keys: KeyRing::new(vec!["k".repeat(64)], DOMAIN.to_owned()).expect("a key that signs"),
        issuer: IssuerVerifier::new(
            issuer.clone(),
            kb_resource(DOMAIN),
            KeyTimings {
                max_age: Duration::from_secs(limits().key_set_max_age_seconds),
                refetch_cooldown: Duration::from_secs(limits().key_refetch_cooldown_seconds),
                fetch_deadline: Duration::from_secs(limits().key_fetch_deadline_seconds),
            },
            http.clone(),
        ),
        archivist: Archivist::new(
            "127.0.0.1",
            CLOSED,
            Credential::Secret(SecretCredential {
                issuer,
                client_id: "gateway".to_owned(),
                client_secret: "unused".to_owned(),
            }),
            http,
        )
        .expect("an Archivist client"),
        bus: compose(plane).await.expect("the plane composes"),
        emit_rates: EmitRates::default(),
        refusals: Refusals::default(),
        queued_bytes: AtomicUsize::new(0),
    })
}
