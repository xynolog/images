//! What the gateway says about itself, the knowledge base, and its caller.

use crate::app::App;
use crate::http::{ApiError, Authenticated, json_response};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::sync::Arc;
use xynolog::types::{
    HealthResponse, ProtectedResourceMetadata, ProtectedResourceMetadataBearerMethodsSupportedItem,
    StatusResponse, StatusResponseFeatures, UserResponse,
};
use xynolog_core::spec::{spec, version};

/// `GET /api/health`, and `GET /` — where a person who typed the host lands.
pub async fn health() -> Response {
    json_response(
        StatusCode::OK,
        &HealthResponse {
            status: "operational".to_owned(),
            message: "Xynolog API is running".to_owned(),
            version: version().to_owned(),
            timestamp: format!("{:.3}", jiff::Timestamp::now()),
        },
    )
}

/// `GET /api/openapi.json`: the spec this build serves, naming this build's
/// version and the URL this gateway is reached at.
pub async fn openapi(State(app): State<Arc<App>>) -> Response {
    let mut document = spec().document.clone();
    let Some(fields) = document.as_object_mut() else {
        return ApiError::internal("serving the spec", "the spec is not an object").into_response();
    };
    let Some(info) = fields.get_mut("info").and_then(Value::as_object_mut) else {
        return ApiError::internal("serving the spec", "the spec states no info").into_response();
    };
    info.insert("version".to_owned(), json!(version()));
    fields.insert(
        "servers".to_owned(),
        json!([{ "url": app.config.public_url, "description": "API Server" }]),
    );
    json_response(StatusCode::OK, &document)
}

/// `GET /.well-known/oauth-protected-resource` (RFC 9728): the issuer whose
/// tokens this knowledge base accepts. `resource` is the audience a token
/// must carry, read off the verifier.
pub async fn protected_resource(State(app): State<Arc<App>>) -> Response {
    json_response(
        StatusCode::OK,
        &ProtectedResourceMetadata {
            resource: app.issuer.audience().to_owned(),
            authorization_servers: vec![app.issuer.issuer().to_owned()],
            bearer_methods_supported: vec![
                ProtectedResourceMetadataBearerMethodsSupportedItem::Header,
            ],
            resource_name: Some(app.config.kb.name.clone()),
        },
    )
}

/// `GET /api/status`: the gateway reports itself, and asks nothing of another service.
pub async fn status(Authenticated(principal): Authenticated) -> Response {
    json_response(
        StatusCode::OK,
        &StatusResponse {
            status: "operational".to_owned(),
            version: version().to_owned(),
            features: StatusResponseFeatures {
                semantic_content: "planned".to_owned(),
                collaboration: "planned".to_owned(),
            },
            message: "Ready to build the future of knowledge management!".to_owned(),
            authenticated_as: principal.email,
        },
    )
}

/// `GET /api/users/me`: the bearer, as this knowledge base names them.
pub async fn me(Authenticated(principal): Authenticated) -> Response {
    json_response(
        StatusCode::OK,
        &UserResponse {
            did: principal.did,
            email: principal.email,
            name: principal.name,
            image: principal.image,
            domain: principal.domain,
        },
    )
}
