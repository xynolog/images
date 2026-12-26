//! The token the gateway mints: a media token for a signed-in caller.

use crate::app::App;
use crate::http::{ApiError, Authenticated, json_response, typed_body};
use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use std::sync::Arc;
use xynolog::types::MediaTokenRequest;

/// `POST /api/tokens/media`: a token naming one file of a resource for the
/// lifetime gateway/media-token.json states, for the links that cannot send a
/// header. The Archivist is not asked whether it holds that file.
pub async fn media(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    body: Body,
) -> Result<Response, ApiError> {
    let request: MediaTokenRequest = typed_body(body, "POST /api/tokens/media").await?;
    let minted = app
        .keys
        .media_token(request.resource_id.as_str(), &request.checksum)
        .map_err(|e| ApiError::internal("minting a media token", e))?;
    Ok(json_response(StatusCode::OK, &minted))
}
