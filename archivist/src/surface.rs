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
use xynolog::gateway_http::UploadField;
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

/// An upload's parts: its text by the names it is sent under, a blank one too,
/// and the bytes of its file. None where the body is not a multipart form.
async fn form_parts(request: Request) -> Option<(HashMap<String, String>, Option<Bytes>)> {
    let mut form = Multipart::from_request(request, &()).await.ok()?;
    let mut fields = HashMap::new();
    let mut file = None;
    while let Some(part) = form.next_field().await.ok()? {
        let name = part.name().unwrap_or_default().to_owned();
        let is_file = part.file_name().is_some();
        let bytes = part.bytes().await.ok()?;
        if name == UploadField::File.name() && is_file {
            file = Some(bytes);
        } else {
            fields.insert(name, String::from_utf8_lossy(&bytes).into_owned());
        }
    }
    Some((fields, file))
}

/// The members that every upload sends and this one does not. One left blank
/// is not sent.
fn missing(fields: &HashMap<String, String>, file: Option<&Bytes>) -> Vec<&'static str> {
    UploadField::ALL
        .into_iter()
        .filter(|member| member.required())
        .filter(|member| match member {
            UploadField::File => file.is_none(),
            _ => fields.get(member.name()).is_none_or(String::is_empty),
        })
        .map(UploadField::name)
        .collect()
}

/// What an upload says of `member`, as a command holds it: nothing where it
/// has no part of that name, nor where a part that is text is blank. A part
/// sent as JSON that is not what the member is refuses the upload, by the
/// member's name. Every member of `ResourceUpload` is named here, so one that
/// Protocol adds does not compile until it is read.
fn stated(fields: &HashMap<String, String>, member: UploadField) -> Result<Option<Value>, String> {
    let name = member.name();
    let Some(sent) = fields.get(name) else {
        return Ok(None);
    };
    let text = || (!sent.is_empty()).then_some(sent);
    let json = || serde_json::from_str::<Value>(sent).map_err(|_| format!("{name} is not JSON"));
    let held = |schema: &str, what: &str| {
        let value = json()?;
        match xynolog_core::spec::problems(schema, &value) {
            Some(_) => Err(format!("{name} is not {what}")),
            None => Ok(Some(value)),
        }
    };
    match member {
        // Its bytes are stored, and the record holds their checksum.
        UploadField::File => Ok(None),
        UploadField::Name
        | UploadField::Format
        | UploadField::StorageUri
        | UploadField::Language
        | UploadField::SourceAnnotationId
        | UploadField::SourceResourceId
        | UploadField::GenerationPrompt
        | UploadField::JobId
        | UploadField::CloneToken => Ok(text().map(|text| json!(text))),
        UploadField::IsDraft | UploadField::ArchiveOriginal => {
            Ok(text().map(|text| json!(text == "true")))
        }
        UploadField::EntityTypes => {
            let names = json()?;
            if !names
                .as_array()
                .is_some_and(|names| names.iter().all(Value::is_string))
            {
                return Err(format!("{name} is not a JSON array of names"));
            }
            Ok(Some(names))
        }
        UploadField::Generator => held("Agent", "an Agent"),
        UploadField::OriginatedFrom => held("ResourceOrigin", "a ResourceOrigin"),
    }
}

/// The command an upload's fields make: a copy when they carry a clone
/// token, a new resource otherwise.
fn recording(
    fields: &HashMap<String, String>,
    principal: &str,
    roles: Vec<String>,
) -> Result<(bool, Object), String> {
    let copies = stated(fields, UploadField::CloneToken)?.is_some();
    let mut command = Object::new();
    command.insert("_userId".into(), json!(principal));
    if !copies && !roles.is_empty() {
        command.insert("_roles".into(), json!(roles));
    }
    let mut source = Object::new();
    for member in UploadField::ALL {
        let read = match member {
            UploadField::Name | UploadField::Format | UploadField::StorageUri => true,
            UploadField::CloneToken | UploadField::ArchiveOriginal => copies,
            _ => !copies,
        };
        if !read {
            continue;
        }
        let Some(value) = stated(fields, member)? else {
            continue;
        };
        match member {
            UploadField::CloneToken => command.insert("token".into(), value),
            UploadField::SourceResourceId => source.insert("resourceId".into(), value),
            UploadField::SourceAnnotationId => source.insert("annotationId".into(), value),
            _ => command.insert(member.name().into(), value),
        };
    }
    if !source.is_empty() {
        command.insert("generatedFrom".into(), Value::Object(source));
    }
    Ok((copies, command))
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

    let Some((fields, file)) = form_parts(request).await else {
        return bad(archivist_messages_http_upload_not_multipart());
    };
    let missing = missing(&fields, file.as_ref());
    if !missing.is_empty() {
        return bad(format!(
            "root: missing required property {}",
            missing.join(", ")
        ));
    }
    let file = file.unwrap_or_default();
    let base = base_media_type(&fields[UploadField::Format.name()]);
    if capabilities_of(&base).is_none() {
        return bad(archivist_messages_http_upload_unsupported_media(&base));
    }
    let archivist = &surface.archivist;
    let uri = &fields[UploadField::StorageUri.name()];
    if let Err(why) = archivist.content.resolve_sent(uri) {
        return bad(why);
    }
    let (is_clone, mut command) = match recording(&fields, &principal, roles) {
        Ok(recording) => recording,
        Err(why) => return bad(why),
    };
    command.insert("contentChecksum".into(), json!(content::checksum(&file)));
    command.insert("byteSize".into(), json!(file.len()));

    // The key names the resource, so an upload sent again finds the one its
    // first attempt recorded, and is held to it before anything is stored.
    let resource_id = keyed_id(&principal, key);
    let _recording = surface.uploads.hold(&resource_id).await;
    let made_by_this_upload: Result<bool, Refusal> = async {
        if let Some(made) = archivist.events(&resource_id)?.first() {
            return commands::repeats(archivist, &command, is_clone, made);
        }
        archivist.content.store(uri, &file).await?;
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
    use super::{form_parts, missing, recording};
    use axum::body::{Body, Bytes};
    use axum::extract::Request;
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use xynolog_archivist_record::Object;

    const PERSON: &str = "did:web:kb.example:users:ada%40kb.example";

    /// The parts of an upload that sends `sent`, read as they arrive.
    async fn read(sent: &[(&str, &str)]) -> (HashMap<String, String>, Option<Bytes>) {
        let parts: String = sent
            .iter()
            .map(|(name, value)| {
                format!(
                    "--part\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
            })
            .collect();
        let request = Request::builder()
            .header("content-type", "multipart/form-data; boundary=part")
            .body(Body::from(format!("{parts}--part--\r\n")))
            .expect("a request");
        form_parts(request).await.expect("a multipart form")
    }

    /// The command made of an upload that sends the text every upload does,
    /// and `sent`.
    async fn recorded(sent: &[(&str, &str)]) -> Result<(bool, Object), String> {
        let every = [
            ("name", "Kept"),
            ("storageUri", "file://docs/kept.md"),
            ("format", "text/markdown"),
        ];
        let (fields, _) = read(&[&every, sent].concat()).await;
        recording(&fields, PERSON, Vec::new())
    }

    #[tokio::test]
    async fn what_every_upload_sends_is_missing_when_it_is_left_out_or_blank() {
        let (fields, file) = read(&[("name", "Kept"), ("format", "")]).await;
        assert_eq!(
            missing(&fields, file.as_ref()),
            ["file", "format", "storageUri"]
        );
    }

    #[tokio::test]
    async fn an_upload_s_origin_is_recorded_as_it_is_given() {
        for origin in [
            json!({ "address": "https://example.org/article?id=7#second", "learned": "given" }),
            json!({ "address": "message:%3Ckept@example.org%3E", "learned": "read" }),
            json!({ "address": "HTTPS://Example.org:443/a/../b", "learned": "stated" }),
        ] {
            let (copies, command) = recorded(&[("originatedFrom", &origin.to_string())])
                .await
                .expect("an origin");
            assert!(!copies);
            assert_eq!(command.get("originatedFrom"), Some(&origin));
        }
        let (_, command) = recorded(&[]).await.expect("an upload");
        assert_eq!(command.get("originatedFrom"), None);
    }

    /// A bad value of a field sent as JSON refuses the upload, in words that
    /// begin with the field's name.
    #[tokio::test]
    async fn a_field_that_is_not_what_it_should_be_is_refused_by_its_name() {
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
                ("originatedFrom", ""),
                ("generator", "not json"),
                ("generator", r#"{"name":"x"}"#),
                ("generator", ""),
                ("entityTypes", "not json"),
                ("entityTypes", r#"[1]"#),
                ("entityTypes", ""),
            ]);
        for (field, value) in refused {
            let error = recorded(&[(field, value)]).await.expect_err(value);
            assert!(error.starts_with(&format!("{field} is not")), "{error}");
        }
    }

    /// The whole command of an upload that sends every field, and of one that
    /// sends a clone token with them: a copy is asked for with four, and the
    /// rest are not read.
    #[tokio::test]
    async fn each_field_of_an_upload_is_where_its_command_holds_it() {
        let origin = json!({ "address": "https://example.org/article", "learned": "stated" });
        let generator = json!({ "@type": "Software", "@id": "did:web:kb.example:agents:worker", "name": "Worker" });
        let (origin_sent, generator_sent) = (origin.to_string(), generator.to_string());
        let mut sent = vec![
            ("language", "en"),
            ("entityTypes", r#"["Person","Place"]"#),
            ("sourceAnnotationId", "ann-1"),
            ("sourceResourceId", "res-1"),
            ("generationPrompt", "Write it"),
            ("originatedFrom", &origin_sent),
            ("generator", &generator_sent),
            ("jobId", "job-1"),
            ("isDraft", "true"),
            ("archiveOriginal", "true"),
        ];
        let (copies, command) = recorded(&sent).await.expect("an upload");
        assert!(!copies);
        let new = json!({
            "_userId": PERSON,
            "name": "Kept",
            "storageUri": "file://docs/kept.md",
            "format": "text/markdown",
            "language": "en",
            "entityTypes": ["Person", "Place"],
            "generatedFrom": { "resourceId": "res-1", "annotationId": "ann-1" },
            "generationPrompt": "Write it",
            "originatedFrom": origin,
            "generator": generator,
            "jobId": "job-1",
            "isDraft": true,
        });
        assert_eq!(Value::Object(command), new);

        sent.push(("cloneToken", "a-token"));
        let (copies, command) = recorded(&sent).await.expect("a copy");
        assert!(copies);
        let copy = json!({
            "_userId": PERSON,
            "name": "Kept",
            "storageUri": "file://docs/kept.md",
            "format": "text/markdown",
            "token": "a-token",
            "archiveOriginal": true,
        });
        assert_eq!(Value::Object(command), copy);
    }

    #[tokio::test]
    async fn a_text_left_blank_is_as_one_not_sent() {
        let blank = [
            "language",
            "sourceAnnotationId",
            "sourceResourceId",
            "generationPrompt",
            "jobId",
            "isDraft",
            "cloneToken",
            "archiveOriginal",
        ]
        .map(|field| (field, ""));
        assert_eq!(recorded(&blank).await, recorded(&[]).await);
    }

    /// A clone has no origin, so what an upload that makes one says of it is
    /// not read, whatever it is.
    #[tokio::test]
    async fn an_origin_sent_with_a_clone_token_is_not_read() {
        let origin = json!({ "address": "https://example.org/article", "learned": "given" });
        for sent in [origin.to_string(), "not json".to_owned()] {
            let (copies, command) =
                recorded(&[("cloneToken", "a-token"), ("originatedFrom", &sent)])
                    .await
                    .expect("a clone");
            assert!(copies);
            assert_eq!(command.get("token"), Some(&Value::from("a-token")));
            assert_eq!(command.get("originatedFrom"), None);
        }
    }
}
