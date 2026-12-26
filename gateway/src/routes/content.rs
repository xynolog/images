//! Bytes in and out, through the Archivist: an upload, of a resource, of one
//! more file for one, of a message or of a text a model is given, is
//! forwarded to it whole; the pipe serves a representation's bytes verbatim,
//! never negotiated or transcoded; the JSON-LD description is its answer, and
//! so are a resource's anchored text, a conversation and a run of one, passed
//! through unread.

use crate::app::App;
use crate::archivist::Upload;
use crate::http::{
    ApiError, Authenticated, ConversationPath, MediaOrBearer, ResourcePath, RunPath, TurnPath,
    idempotency_key, json_response,
};
use crate::principal::Principal;
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use futures::StreamExt;
use opentelemetry::KeyValue;
use opentelemetry::trace::SpanKind;
use serde_json::{Map, Value, json};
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

/// What tells the Archivist that an upload is one it has.
enum ToldBy {
    /// Its `Idempotency-Key`, of one of these lengths.
    Key(&'static RangeInclusive<usize>),
    /// Its path or its bytes. It has no key, and no roles go with it: the
    /// operation takes neither.
    Itself,
}

/// Forward an upload of `principal`'s by `send`. An upload the Archivist took
/// is a write, so the principal making it is named on the record.
async fn forwarded<T>(
    app: &App,
    principal: &Principal,
    headers: &HeaderMap,
    told_by: ToldBy,
    body: Body,
    send: impl AsyncFnOnce(Body, Upload<'_>) -> Result<T, ApiError>,
) -> Result<T, ApiError> {
    let (key, roles) = match told_by {
        ToldBy::Key(lengths) => match idempotency_key(headers, lengths) {
            Ok(key) => (Some(key), principal.roles.as_deref().unwrap_or_default()),
            Err(refusal) => return Err(once_sent(body, refusal).await),
        },
        ToldBy::Itself => (None, &[][..]),
    };
    let upload = Upload {
        content_type: headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default(),
        principal: &principal.did,
        roles,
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
        ToldBy::Key(&crate::limits::limits().upload_key_length),
        body,
        async |body, upload| app.archivist.record_upload(body, upload).await,
    )
    .await?;
    Ok(recorded(resource_id))
}

/// 202, with the id of the resource an upload is.
fn recorded(resource_id: ResourceId) -> Response {
    json_response(
        StatusCode::ACCEPTED,
        &CreateResourceResponse { resource_id },
    )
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
        ToldBy::Key(&crate::limits::limits().representation_key_length),
        body,
        async |body, upload| app.archivist.add_representation(&id, body, upload).await,
    )
    .await?;
    Ok(json_response(StatusCode::ACCEPTED, &added))
}

/// `PUT /conversations/{conversationId}/turns/{turnId}`: the multipart body
/// goes to the Archivist untouched, naming the sender; 202 with the id of the
/// resource the message is.
pub async fn put_message(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    turn: Result<TurnPath, ApiError>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let TurnPath(conversation_id, turn_id) = match turn {
        Ok(turn) => turn,
        Err(refusal) => return Err(once_sent(body, refusal).await),
    };
    let resource_id = forwarded(
        &app,
        &principal,
        &headers,
        ToldBy::Itself,
        body,
        async |body, upload| {
            app.archivist
                .put_message(&conversation_id, &turn_id, body, upload)
                .await
        },
    )
    .await?;
    Ok(recorded(resource_id))
}

/// `POST /given-texts`: the multipart body goes to the Archivist untouched,
/// naming the sender; 202 with the id of the resource that holds the text.
pub async fn put_given_text(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let resource_id = forwarded(
        &app,
        &principal,
        &headers,
        ToldBy::Itself,
        body,
        async |body, upload| app.archivist.put_given_text(body, upload).await,
    )
    .await?;
    Ok(recorded(resource_id))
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
) -> Result<Response, ApiError> {
    let checksum = query.get("checksum").map(String::as_str);
    let mut response = xynolog_telemetry::in_span(
        "content.get.server".to_owned(),
        SpanKind::Server,
        vec![KeyValue::new("resource.id", id.to_string())],
        caller_trace(headers),
        async {
            let mut read = Map::from_iter([("resourceId".to_owned(), json!(id))]);
            if let Some(checksum) = checksum {
                read.insert("checksum".to_owned(), json!(checksum));
            }
            if let Some(range) = headers.get(header::RANGE) {
                let range = String::from_utf8_lossy(range.as_bytes());
                read.insert("range".to_owned(), json!(range));
            }
            bus_log(
                ServiceTelemetryLogLinesBusOpsItem::GET,
                "content",
                &Value::Object(read),
                None,
                None,
                xynolog::trace::active_trace().as_ref(),
            );
            app.archivist.content(id, checksum, headers).await
        },
    )
    .await?;
    if !response.status().is_success() {
        return Ok(response);
    }
    let out = response.headers_mut();
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    if let Ok(link) = HeaderValue::from_str(&format!(
        "</resources/{id}/jsonld>; rel=\"describedby\"; type=\"application/ld+json\""
    )) {
        out.insert(header::LINK, link);
    }
    Ok(response)
}

/// `GET /resources/{id}`: the stored bytes, the display's or those of the
/// representation the query's `checksum` names, or the range of them that the
/// read asks for.
pub async fn pipe(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    ResourcePath(id): ResourcePath,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    bytes_of(&app, &id, &query, &headers).await
}

/// `GET /api/resources/{id}`: the same bytes, to a bearer or to the media
/// token of the file the query's `checksum` names.
pub async fn media_pipe(
    State(app): State<Arc<App>>,
    _access: MediaOrBearer,
    ResourcePath(id): ResourcePath,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    bytes_of(&app, &id, &query, &headers).await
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
    Ok(live(body))
}

/// The Archivist's JSON `body`, of what changes: never cached.
fn live(body: Body) -> Response {
    let mut response = Response::new(body);
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

/// `GET /conversations/{conversationId}`: the Archivist's answer, as it
/// arrives.
pub async fn conversation(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    ConversationPath(id): ConversationPath,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    use opentelemetry::context::FutureExt;
    let held = app.archivist.conversation(&id, None);
    Ok(live(held.with_context(caller_trace(&headers)).await?))
}

/// `GET /conversations/{conversationId}/runs/{runId}`: the Archivist's
/// answer, as it arrives.
pub async fn conversation_run(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    RunPath(id, run_id): RunPath,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    use opentelemetry::context::FutureExt;
    let held = app.archivist.conversation(&id, Some(&run_id));
    Ok(live(held.with_context(caller_trace(&headers)).await?))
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
    Ok(live(body))
}
