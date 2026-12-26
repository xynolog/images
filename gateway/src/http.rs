//! The HTTP edge: what every response carries, errors as the spec's
//! ErrorResponse, and who a request's bearer credential names.

use crate::app::App;
use crate::principal::{Principal, holder_of, principal_from_token};
use crate::refusals::Holder;
use crate::signal::Unavailable;
use axum::body::Body;
use axum::extract::path::ErrorKind;
use axum::extract::rejection::PathRejection;
use axum::extract::{FromRequestParts, Path, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Instant;
use xynolog::errors::TransportErrorCode;
use xynolog::service_texts::{
    gateway_messages_challenges_no_credential, gateway_messages_challenges_refused,
    gateway_messages_messages_conversation_not_found,
    gateway_messages_messages_idempotency_key_length,
    gateway_messages_messages_idempotency_key_not_text, gateway_messages_messages_internal,
    gateway_messages_messages_no_credential, gateway_messages_messages_no_idempotency_key,
    gateway_messages_messages_not_an_id, gateway_messages_messages_not_found,
    gateway_messages_messages_not_json, gateway_messages_messages_refusal_rate,
    gateway_messages_messages_refused_media_token, gateway_messages_messages_refused_token,
    gateway_messages_messages_resource_not_found, gateway_messages_messages_run_not_found,
    gateway_messages_messages_too_large,
};
use xynolog::types::{
    ConversationId, ErrorResponse, LimitRefusal, LimitRefusalCode, ResourceId, RunId, TurnId,
};
use xynolog_http_service::bearer_token;

// ── Every response ───────────────────────────────────────────────────────

const SECURITY_HEADERS: [(&str, &str); 7] = [
    ("x-frame-options", "DENY"),
    ("x-content-type-options", "nosniff"),
    (
        "strict-transport-security",
        "max-age=31536000; includeSubDomains",
    ),
    (
        "content-security-policy",
        "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
    ),
    ("x-xss-protection", "1; mode=block"),
    ("referrer-policy", "no-referrer"),
    (
        "permissions-policy",
        "camera=(), geolocation=(), microphone=(), payment=(), usb=(), interest-cohort=()",
    ),
];

/// A bearer-only API: any origin, never credentials.
fn allow_any_origin(headers: &mut HeaderMap) {
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
}

fn secure(headers: &mut HeaderMap, request_id: &str) {
    for (name, value) in SECURITY_HEADERS {
        headers.insert(name, HeaderValue::from_static(value));
    }
    if let Ok(id) = HeaderValue::from_str(request_id) {
        headers.insert("x-request-id", id);
    }
}

/// CORS, the security headers and a request id on every response, and a log
/// line for every request and response. No line holds a request's query, which
/// a media token comes in.
pub async fn edge(request: Request, next: Next) -> Response {
    let request_id = uuid::Uuid::new_v4().to_string();
    if request.method() == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        let headers = response.headers_mut();
        allow_any_origin(headers);
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET,HEAD,PUT,POST,DELETE,PATCH"),
        );
        if let Some(requested) = request
            .headers()
            .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
        {
            headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, requested.clone());
            headers.insert(
                header::VARY,
                HeaderValue::from_static("Access-Control-Request-Headers"),
            );
        }
        secure(headers, &request_id);
        return response;
    }
    let (method, path) = (
        request.method().to_string(),
        request.uri().path().to_owned(),
    );
    let user_agent = request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown")
        .to_owned();
    let started = Instant::now();
    let mut response = xynolog_logging::REQUEST_ID
        .scope(request_id.clone(), async move {
            xynolog_logging::info(
                "Incoming request",
                json!({ "type": "request_incoming", "method": method, "path": path, "userAgent": user_agent }),
            );
            let response = next.run(request).await;
            let duration = started.elapsed().as_millis() as u64;
            xynolog_logging::info(
                "Outgoing response",
                json!({ "type": "request_outgoing", "method": method, "path": path, "status": response.status().as_u16(), "duration": duration, "durationMs": duration }),
            );
            response
        })
        .await;
    let headers = response.headers_mut();
    allow_any_origin(headers);
    secure(headers, &request_id);
    response
}

// ── Errors ───────────────────────────────────────────────────────────────

/// A JSON body: a 500 when `body` cannot be written as JSON.
pub fn json_response(status: StatusCode, body: &impl Serialize) -> Response {
    match serde_json::to_string(body) {
        Ok(text) => json_text(status, text),
        Err(error) => ApiError::internal("writing a response body", error).into_response(),
    }
}

/// `text`, already JSON, as the body of `status`.
fn json_text(status: StatusCode, text: String) -> Response {
    let mut response = (status, text).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Every error is an ErrorResponse, or a LimitRefusal when a limit refused it.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    body: Value,
    /// Headers the refusal carries: a 401's challenge, a limit's `Retry-After`.
    headers: Vec<(header::HeaderName, String)>,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> ApiError {
        ApiError::stating(
            status,
            ErrorResponse {
                error: message.into(),
                code: None,
                hint: None,
                details: None,
            },
        )
    }

    /// `body`, as the answer `status` carries.
    #[allow(
        clippy::expect_used,
        reason = "an ErrorResponse is strings and a JSON value, which serde_json always writes"
    )]
    fn stating(status: StatusCode, body: ErrorResponse) -> ApiError {
        ApiError {
            status,
            body: serde_json::to_value(body).expect("an ErrorResponse serializes"),
            headers: Vec::new(),
        }
    }

    /// A limit met (LimitRefusal): `code` names it, and `Retry-After` is when
    /// the refusal will have lifted, in whole seconds rounded up.
    pub fn limited(
        status: StatusCode,
        code: LimitRefusalCode,
        message: impl Into<String>,
        retry_after: std::time::Duration,
    ) -> ApiError {
        let seconds = retry_after
            .as_secs()
            .saturating_add(u64::from(retry_after.subsec_nanos() > 0));
        crate::metrics::record_refused(code.as_str());
        #[allow(
            clippy::expect_used,
            reason = "a LimitRefusal is strings, a code and a JSON value, which serde_json always writes"
        )]
        let body = serde_json::to_value(LimitRefusal {
            error: message.into(),
            code,
            hint: None,
            details: None,
        })
        .expect("a LimitRefusal serializes");
        ApiError {
            status,
            body,
            headers: vec![(header::RETRY_AFTER, seconds.to_string())],
        }
    }

    pub fn bad_request(message: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::BAD_REQUEST, message)
    }

    /// 422 `unprocessable`: an `Idempotency-Key` used for two different requests.
    pub fn unprocessable(message: impl Into<String>) -> ApiError {
        ApiError::stating(
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorResponse {
                error: message.into(),
                code: Some(TransportErrorCode::Unprocessable.as_str().to_owned()),
                hint: None,
                details: None,
            },
        )
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn body(&self) -> &Value {
        &self.body
    }

    /// A 500 whose cause goes to the log and never to the caller.
    pub fn internal(what: &str, cause: impl std::fmt::Display) -> ApiError {
        xynolog_logging::error(
            "Unhandled error during request processing",
            json!({ "type": "unhandled_error", "during": what, "error": cause.to_string() }),
        );
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            gateway_messages_messages_internal(),
        )
    }

    pub fn not_found() -> ApiError {
        ApiError::new(StatusCode::NOT_FOUND, gateway_messages_messages_not_found())
    }

    /// The 404 for a conversation the knowledge base does not have.
    pub fn no_conversation() -> ApiError {
        ApiError::new(
            StatusCode::NOT_FOUND,
            gateway_messages_messages_conversation_not_found(),
        )
    }

    /// The 404 for a run its conversation does not have.
    pub fn no_run() -> ApiError {
        ApiError::new(
            StatusCode::NOT_FOUND,
            gateway_messages_messages_run_not_found(),
        )
    }

    /// The plane's 503, for a shared table its broker could not read or
    /// write: the broker went away. The cause goes to the log.
    pub fn unrecorded(during: &str, cause: impl std::fmt::Display) -> ApiError {
        xynolog_logging::warn(
            "The signal plane's broker could not read or write a shared table",
            json!({ "type": "plane_unavailable", "during": during, "error": cause.to_string() }),
        );
        Unavailable.into()
    }
}

impl From<Unavailable> for ApiError {
    fn from(unavailable: Unavailable) -> ApiError {
        ApiError::new(StatusCode::SERVICE_UNAVAILABLE, unavailable.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = json_text(self.status, self.body.to_string());
        for (name, value) in self.headers {
            if let Ok(value) = HeaderValue::from_str(&value) {
                response.headers_mut().insert(name, value);
            }
        }
        response
    }
}

/// What `operation` accepts as its JSON body; an operation the spec gives
/// none is the gateway's fault.
fn declared_body(operation: &str) -> Result<&'static crate::limits::JsonBody, ApiError> {
    crate::limits::json_body(operation).ok_or_else(|| {
        ApiError::internal(
            "reading a request body",
            format!("the spec gives {operation} no JSON body"),
        )
    })
}

/// The JSON body of `operation` ("POST /bus/emit"), whatever its content
/// type, not yet held to its schema: refused with 413 when it is larger than
/// the operation's maxBodyBytes (unread, when its Content-Length says so),
/// and with 400 when it is not JSON.
pub async fn json_body(body: Body, operation: &str) -> Result<Value, ApiError> {
    let accepts = declared_body(operation)?;
    let too_large = || {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            gateway_messages_messages_too_large(&accepts.max_bytes.to_string()),
        )
    };
    let declared = http_body::Body::size_hint(&body).lower();
    if declared > accepts.max_bytes as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(declared as usize);
    let mut data = body.into_data_stream();
    while let Some(chunk) = data.next().await {
        let chunk =
            chunk.map_err(|_| ApiError::bad_request(gateway_messages_messages_not_json()))?;
        if bytes.len().saturating_add(chunk.len()) > accepts.max_bytes {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::bad_request(gateway_messages_messages_not_json()))
}

/// A JSON body held to its operation's schema, 400 when it does not match,
/// then read as its type: once it validates, it cannot fail to decode.
pub fn conforming<T: DeserializeOwned>(value: Value, operation: &str) -> Result<T, ApiError> {
    if let Some(problems) = xynolog_core::spec::problems(&declared_body(operation)?.schema, &value)
    {
        return Err(ApiError::bad_request(problems));
    }
    serde_json::from_value(value).map_err(|e| ApiError::internal("reading a validated body", e))
}

/// The JSON body of `operation` (`json_body`), held to its schema and read as its type (`conforming`).
pub async fn typed_body<T: DeserializeOwned>(body: Body, operation: &str) -> Result<T, ApiError> {
    conforming(json_body(body, operation).await?, operation)
}

/// The request's `Idempotency-Key`, as many characters as `length` allows:
/// 400 when it is missing, is not text, or is shorter or longer.
pub fn idempotency_key<'a>(
    headers: &'a HeaderMap,
    length: &RangeInclusive<usize>,
) -> Result<&'a str, ApiError> {
    let Some(value) = headers.get("idempotency-key") else {
        return Err(ApiError::bad_request(
            gateway_messages_messages_no_idempotency_key(),
        ));
    };
    let Ok(key) = value.to_str() else {
        return Err(ApiError::bad_request(
            gateway_messages_messages_idempotency_key_not_text(),
        ));
    };
    if !length.contains(&key.chars().count()) {
        return Err(ApiError::bad_request(
            gateway_messages_messages_idempotency_key_length(
                &length.start().to_string(),
                &length.end().to_string(),
            ),
        ));
    }
    Ok(key)
}

// ── The bearer credential ────────────────────────────────────────────────

/// The origin the caller reached, which the challenge names: the one its
/// `Host` names, and for a request that names none, `public_url`, the URL the
/// gateway is configured to be reached at.
fn origin(public_url: &str, headers: &HeaderMap) -> String {
    match headers.get(header::HOST).and_then(|h| h.to_str().ok()) {
        Some(host) => format!("http://{host}"),
        None => public_url.trim_end_matches('/').to_owned(),
    }
}

/// The `WWW-Authenticate` challenge on every 401 (RFC 6750 §3), naming the
/// resource's metadata (RFC 9728 §5.1), and `invalid_token` when a token was
/// presented and refused.
pub fn challenge(app: &App, headers: &HeaderMap, invalid: bool) -> String {
    let origin = origin(&app.config.public_url, headers);
    if invalid {
        gateway_messages_challenges_refused(&origin)
    } else {
        gateway_messages_challenges_no_credential(&origin)
    }
}

/// Why a request is answered 401: the `reason` its log line and its count carry.
#[derive(Debug, Clone, Copy)]
pub enum Unauthenticated {
    MissingToken,
    InvalidToken,
    InvalidMediaToken,
}

impl Unauthenticated {
    pub fn as_str(self) -> &'static str {
        match self {
            Unauthenticated::MissingToken => "missing_token",
            Unauthenticated::InvalidToken => "invalid_token",
            Unauthenticated::InvalidMediaToken => "invalid_media_token",
        }
    }
}

/// A refusal past its holder's allowance: 429 `refusal-rate`, and when to
/// return, in place of the 401.
fn past_the_allowance(wait: std::time::Duration) -> ApiError {
    ApiError::limited(
        StatusCode::TOO_MANY_REQUESTS,
        LimitRefusalCode::RefusalRate,
        gateway_messages_messages_refusal_rate(),
        wait,
    )
}

/// Whom a refused token is counted against: the holder it names, or the one
/// count of requests that name none.
fn holder(app: &App, token: &str) -> Holder {
    match holder_of(
        token,
        app.issuer.issuer(),
        &app.config.identity.subject_claim,
    ) {
        Some((issuer, holder)) => Holder::Named { issuer, holder },
        None => Holder::Unnamed,
    }
}

/// The 401 for no credential: the challenge, and a hint naming the header.
/// Counted with every other request that names no holder.
pub fn missing_credential(app: &App, headers: &HeaderMap) -> ApiError {
    if let Err(wait) = app.refusals.count(Holder::Unnamed) {
        return past_the_allowance(wait);
    }
    crate::metrics::record_unauthenticated(Unauthenticated::MissingToken);
    ApiError {
        headers: vec![(header::WWW_AUTHENTICATE, challenge(app, headers, false))],
        ..ApiError::stating(
            StatusCode::UNAUTHORIZED,
            ErrorResponse {
                error: gateway_messages_messages_no_credential(),
                code: None,
                hint: Some("Authentication required: send an `Authorization: Bearer <token>` header. A raw browser navigation to a protected resource is unauthenticated.".to_owned()),
                details: None,
            },
        )
    }
}

/// The 401 for `token`, refused. Counted against the holder it names.
pub fn refused(
    app: &App,
    headers: &HeaderMap,
    token: &str,
    reason: Unauthenticated,
    message: &str,
) -> ApiError {
    if let Err(wait) = app.refusals.count(holder(app, token)) {
        return past_the_allowance(wait);
    }
    crate::metrics::record_unauthenticated(reason);
    ApiError {
        headers: vec![(header::WWW_AUTHENTICATE, challenge(app, headers, true))],
        ..ApiError::new(StatusCode::UNAUTHORIZED, message)
    }
}

/// The verified holder of the request's bearer token.
pub async fn authenticate(
    app: &App,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
) -> Result<Principal, ApiError> {
    let Some(token) = bearer_token(headers) else {
        xynolog_logging::warn(
            "Authentication failed: No token",
            json!({ "type": "auth_failed", "reason": Unauthenticated::MissingToken.as_str(), "path": path, "method": method.as_str() }),
        );
        return Err(missing_credential(app, headers));
    };
    match principal_from_token(
        &token,
        &app.issuer,
        &app.config.kb.domain,
        &app.config.identity.subject_claim,
    )
    .await
    {
        Ok(principal) => {
            xynolog_logging::debug(
                "Authentication successful",
                json!({ "type": "auth_success", "did": principal.did, "email": principal.email, "path": path, "method": method.as_str() }),
            );
            Ok(principal)
        }
        Err(error) => {
            xynolog_logging::warn(
                "Authentication failed: Invalid token",
                json!({ "type": "auth_failed", "reason": Unauthenticated::InvalidToken.as_str(), "path": path, "method": method.as_str(), "error": error }),
            );
            Err(refused(
                app,
                headers,
                &token,
                Unauthenticated::InvalidToken,
                &gateway_messages_messages_refused_token(),
            ))
        }
    }
}

/// A route that needs a verified bearer. Extracted before any body is read.
pub struct Authenticated(pub Principal);

impl FromRequestParts<Arc<App>> for Authenticated {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        app: &Arc<App>,
    ) -> Result<Self, Self::Rejection> {
        authenticate(app, &parts.method, parts.uri.path(), &parts.headers)
            .await
            .map(Authenticated)
    }
}

/// `GET /api/resources/{id}`: a bearer, or in `?token=` the media token of the
/// file the query's `checksum` names.
pub enum MediaOrBearer {
    Media,
    Bearer(Principal),
}

impl FromRequestParts<Arc<App>> for MediaOrBearer {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        app: &Arc<App>,
    ) -> Result<Self, Self::Rejection> {
        // Read as the handler reads it, so the file a token is held to is the
        // file that is then served.
        let query =
            axum::extract::Query::<std::collections::HashMap<String, String>>::try_from_uri(
                &parts.uri,
            )
            .map(|query| query.0)
            .unwrap_or_default();
        let media = query.get("token").filter(|token| !token.is_empty());
        let checksum = query.get("checksum").map(String::as_str);
        let resource = parts
            .uri
            .path()
            .strip_prefix("/api/resources/")
            .filter(|id| !id.is_empty() && !id.contains('/'));
        if let (Some(token), Some(resource), true) = (media, resource, parts.method == Method::GET)
        {
            let resource = percent_encoding::percent_decode_str(resource)
                .decode_utf8_lossy()
                .into_owned();
            return match app.keys.verify_media(token, &resource, checksum) {
                Ok(()) => Ok(MediaOrBearer::Media),
                Err(error) => {
                    xynolog_logging::warn(
                        "Authentication failed: Invalid media token",
                        json!({ "type": "auth_failed", "reason": Unauthenticated::InvalidMediaToken.as_str(), "path": parts.uri.path(), "error": error }),
                    );
                    Err(refused(
                        app,
                        &parts.headers,
                        token,
                        Unauthenticated::InvalidMediaToken,
                        &gateway_messages_messages_refused_media_token(),
                    ))
                }
            };
        }
        authenticate(app, &parts.method, parts.uri.path(), &parts.headers)
            .await
            .map(MediaOrBearer::Bearer)
    }
}

/// The `{id}` of a resource's routes. A path that names anything but a
/// resource's id names no resource: 404, as for an id nothing is stored under.
pub struct ResourcePath(pub ResourceId);

impl<S: Send + Sync> FromRequestParts<S> for ResourcePath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let no_resource = || {
            ApiError::new(
                StatusCode::NOT_FOUND,
                gateway_messages_messages_resource_not_found(),
            )
        };
        let Path(id) = Path::<String>::from_request_parts(parts, state)
            .await
            .map_err(|_| no_resource())?;
        ResourceId::new(id)
            .map(ResourcePath)
            .map_err(|_| no_resource())
    }
}

const CONVERSATION_ID: &str = "conversationId";
const TURN_ID: &str = "turnId";
const RUN_ID: &str = "runId";

/// The path's parameters, each under the name its route gives it, or the name
/// of one that is not UTF-8.
async fn path_params<S: Send + Sync>(
    parts: &mut Parts,
    state: &S,
) -> Result<HashMap<String, String>, String> {
    match Path::from_request_parts(parts, state).await {
        Ok(Path(params)) => Ok(params),
        Err(PathRejection::FailedToDeserializePathParams(failed)) => match failed.into_kind() {
            ErrorKind::InvalidUtf8InPathParam { key } => Err(key),
            other => Err(other.to_string()),
        },
        Err(other) => Err(other.to_string()),
    }
}

/// The id that is the parameter `name`, or `name` when what is there is not
/// one.
fn id_in<I: FromStr>(params: &HashMap<String, String>, name: &str) -> Result<I, String> {
    params
        .get(name)
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| name.to_owned())
}

/// The turn an upload's path names, of its conversation. A parameter that is
/// no id is a 400 that says which.
pub struct TurnPath(pub ConversationId, pub TurnId);

impl<S: Send + Sync> FromRequestParts<S> for TurnPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let named = path_params(parts, state).await.and_then(|params| {
            Ok(TurnPath(
                id_in(&params, CONVERSATION_ID)?,
                id_in(&params, TURN_ID)?,
            ))
        });
        named.map_err(|name| ApiError::bad_request(gateway_messages_messages_not_an_id(&name)))
    }
}

/// The conversation a read's path names. What is no id names none: a 404.
pub struct ConversationPath(pub ConversationId);

impl<S: Send + Sync> FromRequestParts<S> for ConversationPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        path_params(parts, state)
            .await
            .and_then(|params| id_in(&params, CONVERSATION_ID))
            .map(ConversationPath)
            .map_err(|_| ApiError::no_conversation())
    }
}

/// The run a read's path names, of its conversation. What is no id names
/// none: a 404 that says which of the two is not there.
pub struct RunPath(pub ConversationId, pub RunId);

impl<S: Send + Sync> FromRequestParts<S> for RunPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let named = path_params(parts, state).await.and_then(|params| {
            Ok(RunPath(
                id_in(&params, CONVERSATION_ID)?,
                id_in(&params, RUN_ID)?,
            ))
        });
        named.map_err(|name| {
            if name == RUN_ID {
                ApiError::no_run()
            } else {
                ApiError::no_conversation()
            }
        })
    }
}

/// Paths the gateway guards whatever the method, declared or not: a request
/// there is authenticated before it is told the route does not exist.
fn guarded(path: &str) -> bool {
    path == "/api/status"
        || [
            "/bus",
            "/resources",
            "/api/resources",
            "/conversations",
            "/given-texts",
        ]
        .iter()
        .any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

/// Anything the spec does not declare: 404, after authentication where the path is guarded.
pub async fn not_found(
    axum::extract::State(app): axum::extract::State<Arc<App>>,
    request: Request,
) -> Response {
    let (parts, _) = request.into_parts();
    if guarded(parts.uri.path())
        && let Err(refusal) =
            authenticate(&app, &parts.method, parts.uri.path(), &parts.headers).await
    {
        return refusal.into_response();
    }
    ApiError::not_found().into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::in_process::InProcessPlane;
    use crate::testing::app;
    use tower::ServiceExt;
    use xynolog_logging::testing::{logged_by, logging};

    const RESOURCE: &str = "res-1";
    const FILE: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    /// The media token of `RESOURCE`'s `FILE` in each request it can arrive in,
    /// and what the request is answered. A token that opens its file is
    /// answered 503: the Archivist, asked for the bytes, takes no connection.
    fn carrying(token: &str) -> [(String, StatusCode); 6] {
        [
            (
                format!("/api/resources/{RESOURCE}?checksum={FILE}&token={token}"),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            // The parameter's name is read percent-decoded.
            (
                format!("/api/resources/{RESOURCE}?checksum={FILE}&%74oken={token}"),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                format!("/api/resources/{RESOURCE}?token={token}"),
                StatusCode::UNAUTHORIZED,
            ),
            (
                format!("/api/resources/another?checksum={FILE}&token={token}"),
                StatusCode::UNAUTHORIZED,
            ),
            (
                format!("/resources/{RESOURCE}?checksum={FILE}&token={token}"),
                StatusCode::UNAUTHORIZED,
            ),
            (format!("/nowhere?token={token}"), StatusCode::NOT_FOUND),
        ]
    }

    #[tokio::test]
    async fn requests_carrying_a_media_token_are_answered() {
        logging();
        xynolog::bus_log::capture();
        let app = app(Arc::new(InProcessPlane::new())).await;
        let token = app
            .keys
            .media_token(RESOURCE, FILE)
            .expect("a media token")
            .token;
        for (uri, status) in carrying(&token) {
            let request = Request::get(&uri)
                .header(header::USER_AGENT, "a-browser")
                .body(Body::empty())
                .expect("a request");
            let Ok(response) = crate::routes::router(app.clone()).oneshot(request).await;
            assert_eq!(response.status(), status, "{uri}");
        }
        let bus_log = xynolog::bus_log::captured();
        assert!(
            bus_log.iter().any(|line| line.contains(RESOURCE)),
            "{bus_log:?}"
        );
        assert!(
            !bus_log.iter().any(|line| line.contains(&token)),
            "{bus_log:?}"
        );
    }

    #[tokio::test]
    async fn no_line_logged_holds_a_media_token() {
        // The token those requests carried was another process's. Every media
        // token begins with the same header, so that is what is looked for.
        let app = app(Arc::new(InProcessPlane::new())).await;
        let token = app
            .keys
            .media_token(RESOURCE, FILE)
            .expect("a media token")
            .token;
        let (header, _) = token.split_once('.').expect("a JSON Web Token");

        let lines = logged_by("http::tests::requests_carrying_a_media_token_are_answered");
        for line in &lines {
            let line = Value::Object(line.clone()).to_string();
            assert!(!line.contains(header), "{line}");
        }
        let arrived: Vec<_> = lines
            .iter()
            .filter(|line| line.get("type") == Some(&json!("request_incoming")))
            .collect();
        let sent = carrying("");
        assert_eq!(arrived.len(), sent.len());
        for (line, (uri, _)) in arrived.into_iter().zip(sent) {
            let (path, _) = uri.split_once('?').expect("a query");
            let mut line = line.clone();
            line.remove("requestId").expect("a line names its request");
            assert_eq!(
                Value::Object(line),
                json!({
                    "level": "info",
                    "message": "Incoming request",
                    "type": "request_incoming",
                    "method": "GET",
                    "path": path,
                    "userAgent": "a-browser",
                })
            );
        }
    }

    #[test]
    fn the_challenge_names_the_origin_the_host_header_names() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("192.168.2.10:4000"));
        assert_eq!(
            origin("http://localhost:4000", &headers),
            "http://192.168.2.10:4000"
        );
    }

    #[test]
    fn a_request_naming_no_host_is_answered_with_the_configured_public_url() {
        assert_eq!(
            origin("https://kb.example.org/", &HeaderMap::new()),
            "https://kb.example.org"
        );
    }
}
