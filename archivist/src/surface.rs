//! The Archivist's HTTP surface: its health, its event log read by position, a
//! resource's content, description and anchored text, and the upload that
//! stores content and records it.

use crate::archivist::{Archivist, Refusal, locked, primary_representation, read_as, text};
use crate::{anchored, browse, commands, content};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use xynolog::media_types::{base_media_type, capabilities_of};
use xynolog::roles::{XYNOLOG_SERVICE_ROLE, has_role};
use xynolog::service_texts::{
    archivist_messages_http_anchored_text_no_entry,
    archivist_messages_http_anchored_text_not_a_write,
    archivist_messages_http_anchored_text_read_failed,
    archivist_messages_http_anchored_text_stored_not_found,
    archivist_messages_http_anchored_text_write_not_found,
    archivist_messages_http_annotations_not_found,
    archivist_messages_http_content_no_representation, archivist_messages_http_content_no_resource,
    archivist_messages_http_content_read_failed, archivist_messages_http_event_read_failed,
    archivist_messages_http_events_bad_request, archivist_messages_http_jsonld_not_found,
    archivist_messages_http_stream_listing_failed, archivist_messages_http_upload_key_reused,
    archivist_messages_http_upload_not_multipart, archivist_messages_http_upload_refused,
    archivist_messages_http_upload_unattributed, archivist_messages_http_upload_unsupported_media,
};
use xynolog::types::{
    AnchoredTextAbsent, AnchoredTextAbsentKind, AnchoredTextEntries, ArchivistEventsResponse,
    ArchivistHealth, ArchivistHealthActorsItem, ArchivistMessagesUnauthorized, ArchivistStream,
    ArchivistStreamsResponse, CreateResourceResponse, ErrorResponse, RepresentationNotFound,
    RepresentationNotFoundCode, ResourceId,
};
use xynolog_archivist_record::{Object, ids};
use xynolog_http_service::{IssuerVerifier, bearer_token};

pub struct Surface {
    pub archivist: Arc<Archivist>,
    pub verifier: IssuerVerifier,
    pub limits: Limits,
    pub uploads: UploadLocks,
    pub unauthorized: Unauthorized,
}

/// The table's 401: its status, its body's `error`, and the
/// `WWW-Authenticate` header with a token presented and without, each checked
/// at boot as a status and a header.
pub struct Unauthorized {
    status: StatusCode,
    error: String,
    presented: HeaderValue,
    absent: HeaderValue,
}

impl Unauthorized {
    pub fn of(table: ArchivistMessagesUnauthorized) -> Result<Self, String> {
        let header = |value: &str| {
            HeaderValue::from_str(value)
                .map_err(|e| format!("archivist/messages.json's 401 challenge {value:?}: {e}"))
        };
        Ok(Unauthorized {
            status: StatusCode::from_u16(table.status.0)
                .map_err(|e| format!("archivist/messages.json's 401 status: {e}"))?,
            error: table.error,
            presented: header(&table.presented)?,
            absent: header(&table.absent)?,
        })
    }
}

/// One lock for each resource an upload is recording: an upload sent again
/// while the first is recorded waits for it.
#[derive(Default)]
pub struct UploadLocks(Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>);

impl UploadLocks {
    async fn hold(&self, resource_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut held = locked(&self.0);
            held.retain(|_, lock| lock.strong_count() > 0);
            match held.get(resource_id).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(tokio::sync::Mutex::new(()));
                    held.insert(resource_id.to_owned(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        lock.lock_owned().await
    }
}

/// The limits the Archivist's API states: the most each operation that takes
/// a JSON body is sent, the most events one answer of a stream holds, and how
/// long a read of anchored text waits for the Smelter (`x-xynolog-limits`);
/// and the characters an upload's `Idempotency-Key` may have.
pub struct Limits {
    anchored_text: usize,
    stamp: usize,
    events: usize,
    settle_wait: Duration,
    upload_key: RangeInclusive<usize>,
}

impl Limits {
    /// Read from the Archivist's API document; one it does not state is a
    /// document the Archivist was not built against, and it does not start.
    pub fn of(document: &Value) -> Result<Limits, String> {
        let limit = |path: &str, method: &str, key: &str| -> Result<usize, String> {
            document["paths"][path][method]["x-xynolog-limits"][key]
                .as_u64()
                .and_then(|limit| usize::try_from(limit).ok())
                .ok_or_else(|| format!("the Archivist's API states no {key} for {method} {path}"))
        };
        let key = document["paths"]["/resources"]["post"]["parameters"]
            .as_array()
            .and_then(|parameters| {
                parameters
                    .iter()
                    .find(|p| p["in"] == "header" && p["name"] == "Idempotency-Key")
            })
            .map(|parameter| &parameter["schema"])
            .ok_or("the Archivist's API declares no Idempotency-Key for post /resources")?;
        let (Some(shortest), Some(longest)) =
            (key["minLength"].as_u64(), key["maxLength"].as_u64())
        else {
            return Err(
                "the Archivist's API states no minLength and maxLength for post /resources' Idempotency-Key"
                    .into(),
            );
        };
        Ok(Limits {
            anchored_text: limit("/resources/{id}/anchored-text", "put", "maxBodyBytes")?,
            stamp: limit("/anchored-text/stamp", "put", "maxBodyBytes")?,
            events: limit("/events/{resourceId}", "get", "maxEvents")?,
            settle_wait: Duration::from_secs(limit(
                "/resources/{id}/anchored-text",
                "get",
                "settleWaitSeconds",
            )? as u64),
            upload_key: shortest as usize..=longest as usize,
        })
    }
}

type Shared = State<Arc<Surface>>;

fn json_reply(status: StatusCode, body: &impl Serialize) -> Response {
    let body = xynolog::json_number::to_string(body)
        .expect("a reply of the Archivist's API types is JSON, its numbers finite");
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

fn error(status: StatusCode, message: &str) -> Response {
    json_reply(
        status,
        &ErrorResponse {
            error: message.to_owned(),
            code: None,
            hint: None,
            details: None,
        },
    )
}

/// The refusal of a caller that is not a service of this knowledge base: a
/// token of its issuer, for its audience, carrying the service role, is
/// admitted, and anything else is refused alike.
async fn refusal(surface: &Surface, headers: &HeaderMap) -> Option<Response> {
    let presented = bearer_token(headers);
    let admitted = match &presented {
        Some(token) => surface
            .verifier
            .verify(token)
            .await
            .is_ok_and(|claims| has_role(&claims, XYNOLOG_SERVICE_ROLE)),
        None => false,
    };
    if admitted {
        return None;
    }
    let unauthorized = &surface.unauthorized;
    let mut refusal = error(unauthorized.status, &unauthorized.error);
    let challenge = if presented.is_some() {
        &unauthorized.presented
    } else {
        &unauthorized.absent
    };
    refusal
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, challenge.clone());
    Some(refusal)
}

async fn health() -> Response {
    json_reply(
        StatusCode::OK,
        &ArchivistHealth::new(vec![
            ArchivistHealthActorsItem::Stower,
            ArchivistHealthActorsItem::Browser,
            ArchivistHealthActorsItem::CloneTokenManager,
        ]),
    )
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

async fn events(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let from = query
        .get("fromSequence")
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| *n >= 1);
    let (Some(from), true) = (from, ids::is_safe(&resource_id)) else {
        return error(
            StatusCode::BAD_REQUEST,
            &archivist_messages_http_events_bad_request(),
        );
    };
    let read = surface
        .archivist
        .events_from(&resource_id, from, surface.limits.events)
        .and_then(|(events, last_sequence)| {
            Ok(ArchivistEventsResponse {
                events: events
                    .into_iter()
                    .map(|event| read_as(Value::Object(event), "a stored event"))
                    .collect::<Result<_, _>>()?,
                last_sequence,
            })
        });
    match read {
        Ok(answer) => json_reply(StatusCode::OK, &answer),
        Err(refusal) => {
            xynolog_logging::error(
                "Event read failed",
                json!({ "component": "archivist", "resourceId": resource_id, "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_event_read_failed(),
            )
        }
    }
}

async fn streams(State(surface): Shared, headers: HeaderMap) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let listed = surface.archivist.streams().and_then(|streams| {
        Ok(ArchivistStreamsResponse {
            streams: streams
                .into_iter()
                .map(|(stream, last_sequence)| {
                    Ok(ArchivistStream {
                        resource_id: ResourceId::new(stream)?,
                        last_sequence,
                    })
                })
                .collect::<Result<_, Refusal>>()?,
        })
    });
    match listed {
        Ok(listed) => json_reply(StatusCode::OK, &listed),
        Err(refusal) => {
            xynolog_logging::error(
                "Stream listing failed",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_stream_listing_failed(),
            )
        }
    }
}

async fn content(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let view = match ids::is_safe(&resource_id) {
        true => surface.archivist.held_view(&resource_id).ok().flatten(),
        false => None,
    };
    let Some(view) = view else {
        return json_reply(
            StatusCode::NOT_FOUND,
            &RepresentationNotFound {
                error: archivist_messages_http_content_no_resource(&resource_id),
                code: RepresentationNotFoundCode::Resource,
                hint: None,
                details: None,
            },
        );
    };
    let representation = primary_representation(&view);
    let Some(uri) = representation.and_then(|r| text(r, "storageUri")) else {
        return json_reply(
            StatusCode::NOT_FOUND,
            &RepresentationNotFound {
                error: archivist_messages_http_content_no_representation(&resource_id),
                code: RepresentationNotFoundCode::Representation,
                hint: None,
                details: None,
            },
        );
    };
    let media_type = representation
        .and_then(|r| text(r, "mediaType"))
        .unwrap_or("application/octet-stream");
    let opened = match surface.archivist.content.resolve(uri) {
        Ok(path) => tokio::fs::File::open(path).await.map_err(|e| e.to_string()),
        Err(refused) => Err(refused),
    };
    let file = match opened {
        Ok(file) => file,
        Err(why) => {
            xynolog_logging::error(
                "Content read failed",
                json!({ "component": "archivist", "resourceId": resource_id, "error": why }),
            );
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_content_read_failed(),
            );
        }
    };
    let chunks = futures::stream::unfold(file, |mut file| async move {
        let mut chunk = vec![0u8; 64 * 1024];
        match file.read(&mut chunk).await {
            Ok(0) => None,
            Ok(read) => {
                chunk.truncate(read);
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(chunk)), file))
            }
            Err(error) => Some((Err(error), file)),
        }
    });
    let mut response = Body::from_stream(chunks).into_response();
    if let Ok(value) = HeaderValue::from_str(media_type) {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response
}

async fn described(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let graph = match ids::is_safe(&resource_id) {
        true => browse::resource_graph(&surface.archivist, &resource_id),
        false => Ok(None),
    };
    match graph {
        Ok(Some(graph)) => {
            let mut response = json_reply(StatusCode::OK, &graph);
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/ld+json; charset=utf-8"),
            );
            response
        }
        Ok(None) => error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_jsonld_not_found(),
        ),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "internal error"),
    }
}

async fn annotations(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let held = match ids::is_safe(&resource_id) {
        true => browse::resource_annotations(&surface.archivist, &resource_id),
        false => Ok(None),
    };
    match held {
        Ok(Some(held)) => json_reply(StatusCode::OK, &held),
        Ok(None) => error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_annotations_not_found(),
        ),
        Err(refusal) => {
            xynolog_logging::error(
                "Annotations read failed",
                json!({ "component": "archivist", "resourceId": resource_id, "error": refusal.message }),
            );
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

async fn anchored_text(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    // An absence is an answer here, never a 404: an id the record cannot
    // hold is as unknown as one it does not.
    if !ids::is_safe(&resource_id) {
        return json_reply(
            StatusCode::OK,
            &AnchoredTextAbsent {
                kind: AnchoredTextAbsentKind::Unknown,
            },
        );
    }
    match anchored::anchored_text(&surface.archivist, &resource_id, surface.limits.settle_wait)
        .await
    {
        Ok(answer) => json_reply(StatusCode::OK, &answer),
        Err(refusal) => {
            xynolog_logging::error(
                "Anchored-text read failed",
                json!({ "component": "archivist", "resourceId": resource_id, "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_anchored_text_read_failed(),
            )
        }
    }
}

fn bad(message: impl AsRef<str>) -> Response {
    error(StatusCode::BAD_REQUEST, message.as_ref())
}

/// The id of the resource `principal`'s upload under `key` records. The
/// resource is the Archivist's memory of the key, for as long as it is held.
fn keyed_id(principal: &str, key: &str) -> ResourceId {
    let named = serde_json::to_vec(&[principal, key]).expect("two strings serialize");
    ResourceId::new(&content::checksum(&named)[..32])
        .expect("32 hexadecimal digits are a ResourceId")
}

/// The command an upload's fields make: a copy when they carry a clone
/// token, a new resource otherwise.
fn recording(
    fields: &HashMap<String, String>,
    principal: &str,
    roles: Vec<String>,
) -> Result<(bool, Object), String> {
    let mut command = Object::new();
    for key in ["name", "storageUri", "format"] {
        command.insert(key.into(), json!(fields[key]));
    }
    command.insert("_userId".into(), json!(principal));
    if let Some(token) = fields.get("cloneToken") {
        command.insert("token".into(), json!(token));
        if let Some(archive) = fields.get("archiveOriginal") {
            command.insert("archiveOriginal".into(), json!(archive == "true"));
        }
        return Ok((true, command));
    }
    if !roles.is_empty() {
        command.insert("_roles".into(), json!(roles));
    }
    for key in ["language", "generationPrompt", "jobId"] {
        if let Some(value) = fields.get(key) {
            command.insert(key.into(), json!(value));
        }
    }
    if let Some(types) = fields.get("entityTypes") {
        let Ok(parsed) = serde_json::from_str::<Value>(types) else {
            return Err("entityTypes is not JSON".into());
        };
        if !parsed
            .as_array()
            .is_some_and(|names| names.iter().all(Value::is_string))
        {
            return Err("entityTypes is not a JSON array of names".into());
        }
        command.insert("entityTypes".into(), parsed);
    }
    for (key, schema, unlike) in [
        ("generator", "Agent", "is not an Agent"),
        (
            "originatedFrom",
            "ResourceOrigin",
            "is not a ResourceOrigin",
        ),
    ] {
        let Some(sent) = fields.get(key) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(sent) else {
            return Err(format!("{key} is not JSON"));
        };
        if xynolog_core::spec::problems(schema, &parsed).is_some() {
            return Err(format!("{key} {unlike}"));
        }
        command.insert(key.into(), parsed);
    }
    let mut source = Object::new();
    for (field, key) in [
        ("sourceResourceId", "resourceId"),
        ("sourceAnnotationId", "annotationId"),
    ] {
        if let Some(value) = fields.get(field) {
            source.insert(key.into(), json!(value));
        }
    }
    if !source.is_empty() {
        command.insert("generatedFrom".into(), Value::Object(source));
    }
    if let Some(draft) = fields.get("isDraft") {
        command.insert("isDraft".into(), json!(draft == "true"));
    }
    Ok((false, command))
}

async fn upload(State(surface): Shared, request: Request) -> Response {
    // The whole body is taken before anything is answered: a caller still
    // sending when the answer closes the connection reads no answer.
    let (parts, body) = request.into_parts();
    let Ok(body) = axum::body::to_bytes(body, usize::MAX).await else {
        return bad(archivist_messages_http_upload_not_multipart());
    };
    let headers = parts.headers.clone();
    let request = Request::from_parts(parts, Body::from(body));
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let header_text = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let principal = header_text("xynolog-principal");
    if principal.is_empty() {
        return bad(archivist_messages_http_upload_unattributed());
    }
    let Some(key) = headers.get("idempotency-key") else {
        return bad("Idempotency-Key is required: it names the upload on every attempt at it");
    };
    let Ok(key) = key.to_str() else {
        return bad("The Idempotency-Key is not text: only visible ASCII characters");
    };
    let lengths = &surface.limits.upload_key;
    if !lengths.contains(&key.chars().count()) {
        return bad(format!(
            "The Idempotency-Key must be {} to {} characters",
            lengths.start(),
            lengths.end()
        ));
    }
    let roles: Vec<String> = header_text("xynolog-roles")
        .split(',')
        .map(str::trim)
        .filter(|role| !role.is_empty())
        .map(str::to_owned)
        .collect();

    let Ok(mut form) = Multipart::from_request(request, &()).await else {
        return bad(archivist_messages_http_upload_not_multipart());
    };
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut file: Option<Bytes> = None;
    loop {
        let field = match form.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(_) => return bad(archivist_messages_http_upload_not_multipart()),
        };
        let name = field.name().unwrap_or_default().to_owned();
        let is_file = field.file_name().is_some();
        let Ok(bytes) = field.bytes().await else {
            return bad(archivist_messages_http_upload_not_multipart());
        };
        if name == "file" && is_file {
            file = Some(bytes);
        } else if !bytes.is_empty() {
            fields.insert(name, String::from_utf8_lossy(&bytes).into_owned());
        }
    }
    let missing: Vec<&str> = ["name", "format", "storageUri"]
        .into_iter()
        .filter(|key| !fields.contains_key(*key))
        .chain(file.is_none().then_some("file"))
        .collect();
    if !missing.is_empty() {
        return bad(format!(
            "root: missing required property {}",
            missing.join(", ")
        ));
    }
    let file = file.unwrap_or_default();
    let base = base_media_type(&fields["format"]);
    if capabilities_of(&base).is_none() {
        return bad(archivist_messages_http_upload_unsupported_media(&base));
    }
    let (is_clone, mut command) = match recording(&fields, &principal, roles) {
        Ok(recording) => recording,
        Err(why) => return bad(why),
    };
    command.insert("contentChecksum".into(), json!(content::checksum(&file)));
    command.insert("byteSize".into(), json!(file.len()));

    // The key names the resource, so an upload sent again finds the one its
    // first attempt recorded, and is held to it before anything is stored.
    let archivist = &surface.archivist;
    let resource_id = keyed_id(&principal, key);
    let _recording = surface.uploads.hold(&resource_id).await;
    let made_by_this_upload: Result<bool, Refusal> = async {
        if let Some(made) = archivist.events(&resource_id)?.first() {
            return commands::repeats(archivist, &command, is_clone, made);
        }
        archivist
            .content
            .store(&fields["storageUri"], &file)
            .await?;
        if is_clone {
            commands::clone_create(archivist, &command, &resource_id).await?;
        } else {
            commands::yield_create(archivist, &command, &resource_id).await?;
        }
        Ok(true)
    }
    .await;
    match made_by_this_upload {
        Ok(true) => json_reply(StatusCode::OK, &CreateResourceResponse { resource_id }),
        Ok(false) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &archivist_messages_http_upload_key_reused(),
        ),
        Err(refusal) => {
            xynolog_logging::warn(
                "Upload not recorded",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_upload_refused(&refusal.message),
            )
        }
    }
}

/// The whole body of a request, as JSON, from an admitted caller, of no
/// more than `limit` bytes. A body whose length says it is more is refused
/// before any of it is read. Otherwise the body is taken before anything is
/// answered: a caller still sending when the answer closes the connection
/// reads no answer.
async fn admitted_json(
    surface: &Surface,
    request: Request,
    limit: usize,
) -> Result<Value, Box<Response>> {
    let (parts, body) = request.into_parts();
    let declared = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|length| length > limit as u64) {
        return Err(Box::new(too_large(limit)));
    }
    // Past the limit, or cut off: either way no body of at most `limit` bytes arrived.
    let bytes = axum::body::to_bytes(body, limit).await;
    if let Some(refusal) = refusal(surface, &parts.headers).await {
        return Err(Box::new(refusal));
    }
    let Ok(bytes) = bytes else {
        return Err(Box::new(too_large(limit)));
    };
    serde_json::from_slice(&bytes).map_err(|_| Box::new(bad("The body is not JSON")))
}

fn too_large(limit: usize) -> Response {
    error(
        StatusCode::PAYLOAD_TOO_LARGE,
        &format!("The body is larger than {limit} bytes, this operation's maxBodyBytes"),
    )
}

fn is_checksum(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

async fn store_anchored_text(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    request: Request,
) -> Response {
    let write = match admitted_json(&surface, request, surface.limits.anchored_text).await {
        Ok(write) => write,
        Err(answer) => return *answer,
    };
    if let Some(problems) = xynolog_core::spec::problems("AnchoredTextWrite", &write) {
        return bad(archivist_messages_http_anchored_text_not_a_write(&problems));
    }
    if !ids::is_safe(&resource_id) {
        return error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_anchored_text_write_not_found(),
        );
    }
    let (Some(checksum), Some(entry)) = (
        write["contentChecksum"].as_str(),
        write["entry"].as_object(),
    ) else {
        return bad(archivist_messages_http_anchored_text_not_a_write(
            "its contentChecksum is not text, or its entry is not an object",
        ));
    };
    match anchored::store(&surface.archivist, &resource_id, checksum, entry) {
        Ok(anchored::Checked::Done(())) => no_content(),
        Ok(anchored::Checked::Unheld) => error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_anchored_text_write_not_found(),
        ),
        Ok(anchored::Checked::Stale(has)) => stale(has.as_deref(), checksum),
        Err(refusal) => {
            xynolog_logging::error(
                "Anchored-text entry not stored",
                json!({ "component": "archivist", "resourceId": resource_id, "error": refusal.message }),
            );
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// The content a caller read is not the resource's: the answer names the
/// checksum the resource's content has.
fn stale(has: Option<&str>, checksum: &str) -> Response {
    error(
        StatusCode::CONFLICT,
        &match has {
            Some(has) => format!(
                "The resource's content is {has}, not {checksum}: derive its text from what it is now"
            ),
            None => format!("The resource has no content to be {checksum}"),
        },
    )
}

async fn stored_anchored_text(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let Some(checksum) = query
        .get("contentChecksum")
        .filter(|c| is_checksum(c))
        .cloned()
    else {
        return bad("contentChecksum must be 64 lowercase hexadecimal digits");
    };
    if !ids::is_safe(&resource_id) {
        return error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_anchored_text_stored_not_found(),
        );
    }
    match anchored::stored(&surface.archivist, &resource_id, &checksum) {
        Ok(anchored::Checked::Done(Some(entry))) => json_reply(StatusCode::OK, &entry),
        Ok(anchored::Checked::Done(None)) => error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_anchored_text_no_entry(),
        ),
        Ok(anchored::Checked::Unheld) => error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_anchored_text_stored_not_found(),
        ),
        Ok(anchored::Checked::Stale(has)) => stale(has.as_deref(), &checksum),
        Err(refusal) => {
            xynolog_logging::error(
                "Anchored-text entry read failed",
                json!({ "component": "archivist", "resourceId": resource_id, "error": refusal.message }),
            );
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

async fn anchored_text_keys(State(surface): Shared, headers: HeaderMap) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    match anchored::keys(&surface.archivist) {
        Ok(checksums) => json_reply(StatusCode::OK, &AnchoredTextEntries { checksums }),
        Err(refusal) => {
            xynolog_logging::error(
                "Anchored-text keys not listed",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

async fn state_anchored_text_stamp(State(surface): Shared, request: Request) -> Response {
    let stated = match admitted_json(&surface, request, surface.limits.stamp).await {
        Ok(stated) => stated,
        Err(answer) => return *answer,
    };
    if let Some(problems) = xynolog_core::spec::problems("AnchoredTextStamp", &stated) {
        return bad(format!("The body is no AnchoredTextStamp: {problems}"));
    }
    let Some(stamp) = stated["stamp"].as_str() else {
        return bad("The body is no AnchoredTextStamp");
    };
    match anchored::state_stamp(&surface.archivist, stamp) {
        Ok(()) => no_content(),
        Err(refusal) => {
            xynolog_logging::error(
                "Anchored-text stamp not stated",
                json!({ "component": "archivist", "stamp": stamp, "error": refusal.message }),
            );
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

pub fn router(surface: Arc<Surface>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/events", get(streams))
        .route("/events/{resourceId}", get(events))
        .route("/resources", post(upload))
        .route("/resources/{id}/content", get(content))
        .route("/resources/{id}/jsonld", get(described))
        .route("/resources/{id}/annotations", get(annotations))
        .route(
            "/resources/{id}/anchored-text",
            get(anchored_text).put(store_anchored_text),
        )
        .route("/anchored-text/entries", get(anchored_text_keys))
        .route(
            "/resources/{id}/anchored-text/stored",
            get(stored_anchored_text),
        )
        .route("/anchored-text/stamp", put(state_anchored_text_stamp))
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .layer(DefaultBodyLimit::disable())
        .with_state(surface)
}

#[cfg(test)]
mod tests {
    use super::recording;
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use xynolog_archivist_record::Object;

    const PERSON: &str = "did:web:kb.example:users:ada%40kb.example";

    /// The command made of an upload that sends what every upload does, and
    /// `sent`.
    fn recorded(sent: &[(&str, &str)]) -> Result<(bool, Object), String> {
        let fields = [
            ("name", "Kept"),
            ("storageUri", "file://docs/kept.md"),
            ("format", "text/markdown"),
        ]
        .iter()
        .chain(sent)
        .map(|(field, value)| ((*field).to_owned(), (*value).to_owned()))
        .collect::<HashMap<_, _>>();
        recording(&fields, PERSON, Vec::new())
    }

    #[test]
    fn an_upload_s_origin_is_recorded_as_it_is_given() {
        for origin in [
            json!({ "address": "https://example.org/article?id=7#second", "learned": "given" }),
            json!({ "address": "message:%3Ckept@example.org%3E", "learned": "read" }),
            json!({ "address": "HTTPS://Example.org:443/a/../b", "learned": "stated" }),
        ] {
            let (copies, command) =
                recorded(&[("originatedFrom", &origin.to_string())]).expect("an origin");
            assert!(!copies);
            assert_eq!(command.get("originatedFrom"), Some(&origin));
        }
        let (_, command) = recorded(&[]).expect("an upload");
        assert_eq!(command.get("originatedFrom"), None);
    }

    /// A bad value of a field sent as JSON refuses the upload, in words that
    /// begin with the field's name.
    #[test]
    fn a_field_that_is_not_what_it_should_be_is_refused_by_its_name() {
        let address = "https://example.org/article";
        let not_origins = [
            json!(address),
            json!({ "address": address }),
            json!({ "learned": "given" }),
            json!({ "address": address, "learned": "guessed" }),
            json!({ "address": "example.org/article", "learned": "given" }),
            json!({ "address": address, "learned": "given", "title": "An article" }),
        ]
        .map(|value| value.to_string());
        let refused = not_origins
            .iter()
            .map(|value| ("originatedFrom", value.as_str()))
            .chain([
                ("originatedFrom", address),
                ("generator", "not json"),
                ("generator", r#"{"name":"x"}"#),
                ("entityTypes", "not json"),
                ("entityTypes", r#"[1]"#),
            ]);
        for (field, value) in refused {
            let error = recorded(&[(field, value)]).expect_err(value);
            assert!(error.starts_with(&format!("{field} is not")), "{error}");
        }
    }

    /// A clone has no origin, so what an upload that makes one says of it is
    /// not read, whatever it is.
    #[test]
    fn an_origin_sent_with_a_clone_token_is_not_read() {
        let origin = json!({ "address": "https://example.org/article", "learned": "given" });
        for sent in [origin.to_string(), "not json".to_owned()] {
            let (copies, command) =
                recorded(&[("cloneToken", "a-token"), ("originatedFrom", &sent)]).expect("a clone");
            assert!(copies);
            assert_eq!(command.get("token"), Some(&Value::from("a-token")));
            assert_eq!(command.get("originatedFrom"), None);
        }
    }
}
