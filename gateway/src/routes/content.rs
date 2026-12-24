//! Bytes in and out, through the Archivist: an upload, of a resource or of
//! one more file for one, is forwarded to it whole; the pipe serves a
//! representation's bytes verbatim, never negotiated or transcoded; the
//! JSON-LD description is its answer, and so is a resource's anchored text,
//! passed through unread.

use crate::app::App;
use crate::archivist::Upload;
use crate::http::{
    ApiError, Authenticated, MediaOrBearer, ResourcePath, idempotency_key, json_response,
};
use crate::principal::Principal;
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use futures::StreamExt;
use opentelemetry::KeyValue;
use opentelemetry::trace::SpanKind;
use serde_json::json;
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;
use xynolog::bus_log::bus_log;
use xynolog::service_texts::gateway_messages_messages_resource_not_found;
use xynolog::types::{CreateResourceResponse, ResourceId, ServiceTelemetryLogLinesBusOpsItem};

fn caller_trace(headers: &HeaderMap) -> opentelemetry::Context {
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    xynolog::trace::continued(get("traceparent"), get("tracestate"))
}

/// Forward an upload of `principal`'s by `send`, under its key, which must be
/// of one of `lengths`. An upload the Archivist took is a write, so the
/// principal making it is named on the record.
async fn forwarded<T>(
    app: &App,
    principal: &Principal,
    headers: &HeaderMap,
    lengths: &RangeInclusive<usize>,
    body: Body,
    send: impl AsyncFnOnce(Body, Upload<'_>) -> Result<T, ApiError>,
) -> Result<T, ApiError> {
    let key = match idempotency_key(headers, lengths) {
        Ok(key) => key,
        Err(refusal) => return Err(once_sent(body, refusal).await),
    };
    let upload = Upload {
        content_type: headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default(),
        principal: &principal.did,
        roles: principal.roles.as_deref().unwrap_or_default(),
        key,
    };
    let answer = xynolog_telemetry::in_span(
        "content.put.server".to_owned(),
        SpanKind::Server,
        Vec::new(),
        caller_trace(headers),
        send(body, upload),
    )
    .await?;
    if let Err(unavailable) =
        crate::routes::bus::publish_profile(app.bus.plane.as_ref(), principal).await
    {
        xynolog_logging::warn(
            "[bus PROFILE-DROPPED] the signal plane could not carry an uploader's name",
            json!({ "component": "bus", "did": principal.did, "error": unavailable.to_string() }),
        );
    }
    Ok(answer)
}

/// `POST /resources`: the multipart body goes to the Archivist untouched,
/// naming the uploader, with the upload's key, which the Archivist answers a
/// repeat by; 202 with the id it recorded.
pub async fn upload(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let resource_id = forwarded(
        &app,
        &principal,
        &headers,
        &crate::limits::limits().upload_key_length,
        body,
        async |body, upload| app.archivist.record_upload(body, upload).await,
    )
    .await?;
    Ok(json_response(
        StatusCode::ACCEPTED,
        &CreateResourceResponse { resource_id },
    ))
}

/// `POST /resources/{id}/representations`: the multipart body goes to the
/// Archivist untouched, naming the uploader; 202 with the representation the
/// resource holds of it.
pub async fn add_representation(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    resource: Result<ResourcePath, ApiError>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let ResourcePath(id) = match resource {
        Ok(resource) => resource,
        Err(refusal) => return Err(once_sent(body, refusal).await),
    };
    let added = forwarded(
        &app,
        &principal,
        &headers,
        &crate::limits::limits().representation_key_length,
        body,
        async |body, upload| app.archivist.add_representation(&id, body, upload).await,
    )
    .await?;
    Ok(json_response(StatusCode::ACCEPTED, &added))
}

/// `refusal`, answered once the whole upload has arrived. A client still
/// sending its file when the answer closes the connection is reset, and
/// reads no answer. Nothing of the body is kept.
async fn once_sent(body: Body, refusal: ApiError) -> ApiError {
    let mut data = body.into_data_stream();
    while let Some(Ok(_)) = data.next().await {}
    refusal
}

async fn bytes_of(
    app: &App,
    id: &ResourceId,
    query: &HashMap<String, String>,
    headers: &HeaderMap,
    cache_control: &'static str,
) -> Result<Response, ApiError> {
    let checksum = query.get("checksum").map(String::as_str);
    let (body, media_type) = xynolog_telemetry::in_span(
        "content.get.server".to_owned(),
        SpanKind::Server,
        vec![KeyValue::new("resource.id", id.to_string())],
        caller_trace(headers),
        async {
            bus_log(
                ServiceTelemetryLogLinesBusOpsItem::GET,
                "content",
                &match checksum {
                    Some(checksum) => json!({ "resourceId": id, "checksum": checksum }),
                    None => json!({ "resourceId": id }),
                },
                None,
                None,
                xynolog::trace::active_trace().as_ref(),
            );
            app.archivist.content(id, checksum).await
        },
    )
    .await?;
    let mut response = Response::new(body);
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&media_type)
            .unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    if let Ok(link) = HeaderValue::from_str(&format!(
        "</resources/{id}/jsonld>; rel=\"describedby\"; type=\"application/ld+json\""
    )) {
        out.insert(header::LINK, link);
    }
    Ok(response)
}

/// `GET /resources/{id}`: the stored bytes, the display's or those of the
/// representation the query's `checksum` names, private to the bearer's
/// caches.
pub async fn pipe(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    ResourcePath(id): ResourcePath,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    bytes_of(
        &app,
        &id,
        &query,
        &headers,
        "private, max-age=31536000, immutable",
    )
    .await
}

/// `GET /api/resources/{id}`: the same bytes, to a bearer or to the
/// resource's media token; public, since the token is part of the URL.
pub async fn media_pipe(
    State(app): State<Arc<App>>,
    _access: MediaOrBearer,
    ResourcePath(id): ResourcePath,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    bytes_of(
        &app,
        &id,
        &query,
        &headers,
        "public, max-age=31536000, immutable",
    )
    .await
}

/// `GET /resources/{id}/jsonld`: the Archivist's JSON-LD description. Live data: never cached.
pub async fn description(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    ResourcePath(id): ResourcePath,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    use opentelemetry::context::FutureExt;
    let described = app
        .archivist
        .describe(&id)
        .with_context(caller_trace(&headers))
        .await?;
    let Some(description) = described else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            gateway_messages_messages_resource_not_found(),
        ));
    };
    let mut response = json_response(StatusCode::OK, &description);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/ld+json; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(response)
}

/// `GET /resources/{id}/annotations`: the Archivist's answer, as it arrives.
/// Annotations change: never cached.
pub async fn annotations(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    ResourcePath(id): ResourcePath,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    use opentelemetry::context::FutureExt;
    let held = app
        .archivist
        .annotations(&id)
        .with_context(caller_trace(&headers))
        .await?;
    let Some(body) = held else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            gateway_messages_messages_resource_not_found(),
        ));
    };
    let mut response = Response::new(body);
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(response)
}

/// `GET /resources/{id}/anchored-text`: the Archivist's answer, as it
/// arrives. An answer of `not-yet` becomes the text: never cached.
pub async fn anchored_text(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    ResourcePath(id): ResourcePath,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    use opentelemetry::context::FutureExt;
    let body = app
        .archivist
        .anchored_text(&id)
        .with_context(caller_trace(&headers))
        .await?;
    let mut response = Response::new(body);
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(response)
}
