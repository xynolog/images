//! A stream at a knowledge base's gateway, as the service's agent.

use std::sync::Arc;
use xynolog::timing::TransportTiming;
use xynolog_http_transport::agent::AgentToken;
use xynolog_http_transport::transport::{HttpTransport, HttpTransportConfig};

/// A stream at the gateway `agent` signed in at, naming `channels`, as that
/// agent. It opens in the background, and is its maker's to close.
pub fn naming(
    channels: Vec<&'static str>,
    agent: &Arc<AgentToken>,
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
