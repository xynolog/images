//! The Archivist's HTTP surface: its health, its event log read by position, a
//! resource's content, description and anchored text, a conversation and its
//! runs, and the uploads that store content and record it: a resource's, one
//! more file's of a resource, a conversation's message, and a text a model is
//! given.

mod file;

use crate::archivist::{Archivist, Refusal, display, read_as, representation_of, text};
use crate::browse::RunRead;
use crate::conversations::{GivenText, Message, NoText, NotAdded, NotKept};
use crate::representations::{Addition, SentFile, Unaddable, add, bring, said_made_with};
use crate::{anchored, browse, commands, content, conversations};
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
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLockWriteGuard;
use xynolog::gateway_http::{MessageUploadField, RepresentationUploadField, ResourceUploadField};
use xynolog::media_types::{base_media_type, capabilities_of};
use xynolog::roles::{XYNOLOG_SERVICE_ROLE, has_role};
use xynolog::service_texts::{
    archivist_messages_http_anchored_text_no_entry,
    archivist_messages_http_anchored_text_not_a_write,
    archivist_messages_http_anchored_text_read_failed,
    archivist_messages_http_anchored_text_stored_not_found,
    archivist_messages_http_anchored_text_write_not_found,
    archivist_messages_http_annotations_not_found, archivist_messages_http_content_no_checksum,
    archivist_messages_http_content_no_representation, archivist_messages_http_content_no_resource,
    archivist_messages_http_content_read_failed,
    archivist_messages_http_conversation_events_bad_request,
    archivist_messages_http_conversation_events_read_failed,
    archivist_messages_http_conversation_read_not_found,
    archivist_messages_http_given_made_otherwise, archivist_messages_http_given_no_text,
    archivist_messages_http_given_not_json, archivist_messages_http_given_not_multipart,
    archivist_messages_http_given_refused, archivist_messages_http_given_unattributed,
    archivist_messages_http_jsonld_not_found, archivist_messages_http_message_another,
    archivist_messages_http_message_misplaced, archivist_messages_http_message_not_an_id,
    archivist_messages_http_message_not_multipart, archivist_messages_http_message_refused,
    archivist_messages_http_message_unattributed,
    archivist_messages_http_message_unsupported_media,
    archivist_messages_http_principal_events_bad_request,
    archivist_messages_http_principal_events_read_failed,
    archivist_messages_http_representation_no_resource,
    archivist_messages_http_representation_not_multipart,
    archivist_messages_http_representation_place_empty,
    archivist_messages_http_representation_place_invalid,
    archivist_messages_http_representation_place_taken,
    archivist_messages_http_representation_refused,
    archivist_messages_http_representation_unattributed,
    archivist_messages_http_representation_unsupported_media,
    archivist_messages_http_resource_events_bad_request,
    archivist_messages_http_resource_events_read_failed,
    archivist_messages_http_run_read_no_conversation, archivist_messages_http_run_read_not_found,
    archivist_messages_http_stream_listing_failed, archivist_messages_http_upload_key_reused,
    archivist_messages_http_upload_not_multipart, archivist_messages_http_upload_place_empty,
    archivist_messages_http_upload_place_invalid, archivist_messages_http_upload_place_taken,
    archivist_messages_http_upload_refused, archivist_messages_http_upload_unattributed,
    archivist_messages_http_upload_unsupported_media,
    archivist_messages_http_vocabulary_events_bad_request,
    archivist_messages_http_vocabulary_events_read_failed,
};
use xynolog::types::{
    AddRepresentationResponse, AnchoredTextAbsent, AnchoredTextAbsentKind, AnchoredTextEntries,
    ArchivistEventsResponse, ArchivistHealth, ArchivistHealthActorsItem,
    ArchivistMessagesUnauthorized, ArchivistStream, ArchivistStreamName, ArchivistStreamsResponse,
    ContentFormat, ConversationId, CreateResourceResponse, ErrorResponse, GivenTextUpload,
    MessageUpload, PrincipalDid, RepresentationNotFound, RepresentationNotFoundCode, ResourceId,
    RunId, TurnId,
};
use xynolog_archivist_record::names::Place;
use xynolog_archivist_record::{Object, ids};
use xynolog_core::streams::StreamName;
use xynolog_http_service::{IssuerVerifier, bearer_token};

pub struct Surface {
    pub archivist: Arc<Archivist>,
    pub verifier: IssuerVerifier,
    pub limits: Limits,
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

/// The limits the Archivist's API states: the most each operation that takes
/// a JSON body is sent, the most events one answer of a stream of each kind
/// holds, and how long a read of anchored text waits for the Smelter
/// (`x-xynolog-limits`); and the characters the `Idempotency-Key` of each kind of upload may have.
pub struct Limits {
    anchored_text: usize,
    stamp: usize,
    resource_events: usize,
    vocabulary_events: usize,
    principal_events: usize,
    conversation_events: usize,
    settle_wait: Duration,
    upload_key: RangeInclusive<usize>,
    representation_key: RangeInclusive<usize>,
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
        let key = |path: &str| -> Result<RangeInclusive<usize>, String> {
            let schema = document["paths"][path]["post"]["parameters"]
                .as_array()
                .and_then(|parameters| {
                    parameters
                        .iter()
                        .find(|p| p["in"] == "header" && p["name"] == "Idempotency-Key")
                })
                .map(|parameter| &parameter["schema"])
                .ok_or_else(|| {
                    format!("the Archivist's API declares no Idempotency-Key for post {path}")
                })?;
            let (Some(shortest), Some(longest)) =
                (schema["minLength"].as_u64(), schema["maxLength"].as_u64())
            else {
                return Err(format!(
                    "the Archivist's API states no minLength and maxLength for post {path}'s Idempotency-Key"
                ));
            };
            Ok(shortest as usize..=longest as usize)
        };
        Ok(Limits {
            anchored_text: limit("/resources/{id}/anchored-text", "put", "maxBodyBytes")?,
            stamp: limit("/anchored-text/stamp", "put", "maxBodyBytes")?,
            resource_events: limit("/events/resources/{resourceId}", "get", "maxEvents")?,
            vocabulary_events: limit("/events/vocabulary", "get", "maxEvents")?,
            principal_events: limit("/events/principals/{principalDid}", "get", "maxEvents")?,
            conversation_events: limit(
                "/events/conversations/{conversationId}",
                "get",
                "maxEvents",
            )?,
            settle_wait: Duration::from_secs(limit(
                "/resources/{id}/anchored-text",
                "get",
                "settleWaitSeconds",
            )? as u64),
            upload_key: key("/resources")?,
            representation_key: key("/resources/{id}/representations")?,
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

async fn resource_events(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let read = StreamRead {
        stream: ResourceId::new(resource_id).ok().map(StreamName::Resource),
        at_most: surface.limits.resource_events,
        bad_request: archivist_messages_http_resource_events_bad_request,
        failed: archivist_messages_http_resource_events_read_failed,
    };
    read.answered(&surface, &query, &headers).await
}

async fn vocabulary_events(
    State(surface): Shared,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let read = StreamRead {
        stream: Some(StreamName::Vocabulary),
        at_most: surface.limits.vocabulary_events,
        bad_request: archivist_messages_http_vocabulary_events_bad_request,
        failed: archivist_messages_http_vocabulary_events_read_failed,
    };
    read.answered(&surface, &query, &headers).await
}

async fn principal_events(
    State(surface): Shared,
    Path(principal_did): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let read = StreamRead {
        stream: PrincipalDid::new(principal_did)
            .ok()
            .map(StreamName::Principal),
        at_most: surface.limits.principal_events,
        bad_request: archivist_messages_http_principal_events_bad_request,
        failed: archivist_messages_http_principal_events_read_failed,
    };
    read.answered(&surface, &query, &headers).await
}

async fn conversation_events(
    State(surface): Shared,
    Path(conversation_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let read = StreamRead {
        stream: ConversationId::new(conversation_id)
            .ok()
            .map(StreamName::Conversation),
        at_most: surface.limits.conversation_events,
        bad_request: archivist_messages_http_conversation_events_bad_request,
        failed: archivist_messages_http_conversation_events_read_failed,
    };
    read.answered(&surface, &query, &headers).await
}

/// A read of a stream by position, and what its operation says of it.
struct StreamRead {
    /// None where the path names no stream of the operation's kind.
    stream: Option<StreamName>,
    at_most: usize,
    bad_request: fn() -> String,
    failed: fn() -> String,
}

impl StreamRead {
    async fn answered(
        self,
        surface: &Surface,
        query: &HashMap<String, String>,
        headers: &HeaderMap,
    ) -> Response {
        if let Some(refusal) = refusal(surface, headers).await {
            return refusal;
        }
        let from = query
            .get("fromSequence")
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<u64>().ok())
            .filter(|n| *n >= 1);
        let (Some(from), Some(stream)) = (from, self.stream) else {
            return error(StatusCode::BAD_REQUEST, &(self.bad_request)());
        };
        let read = surface
            .archivist
            .events_from(&stream, from, self.at_most)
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
                    json!({ "component": "archivist", "stream": stream.to_string(), "error": refusal.message }),
                );
                error(StatusCode::INTERNAL_SERVER_ERROR, &(self.failed)())
            }
        }
    }
}

async fn streams(State(surface): Shared, headers: HeaderMap) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    match surface.archivist.streams() {
        Ok(streams) => json_reply(
            StatusCode::OK,
            &ArchivistStreamsResponse {
                streams: streams
                    .into_iter()
                    .map(|(stream, last_sequence)| ArchivistStream {
                        name: ArchivistStreamName(stream.to_string()),
                        last_sequence,
                    })
                    .collect(),
            },
        ),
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
    Query(query): Query<HashMap<String, String>>,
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
    let not_held = |error: String| {
        json_reply(
            StatusCode::NOT_FOUND,
            &RepresentationNotFound {
                error,
                code: RepresentationNotFoundCode::Representation,
                hint: None,
                details: None,
            },
        )
    };
    // The display, or the representation a checksum names: the display
    // again, where another has the same bytes.
    let representation = match query.get("checksum") {
        None => display(&view),
        Some(checksum) => {
            let named = representation_of(&view, checksum);
            if named.is_none() {
                return not_held(archivist_messages_http_content_no_checksum(
                    &resource_id,
                    checksum,
                ));
            }
            named
        }
    };
    let Some(uri) = representation.and_then(|r| text(r, "storageUri")) else {
        return not_held(archivist_messages_http_content_no_representation(
            &resource_id,
        ));
    };
    let media_type = representation
        .and_then(|r| text(r, "mediaType"))
        .unwrap_or("application/octet-stream");
    let served = match surface.archivist.content.resolve(uri) {
        Ok(path) => file::served(&resource_id, path, media_type, &headers)
            .await
            .map_err(|e| e.to_string()),
        Err(refused) => Err(refused),
    };
    served.unwrap_or_else(|why| {
        log_unread(&resource_id, &why);
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &archivist_messages_http_content_read_failed(),
        )
    })
}

fn log_unread(resource_id: &str, why: &str) {
    xynolog_logging::error(
        "Content read failed",
        json!({ "component": "archivist", "resourceId": resource_id, "error": why }),
    );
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

/// The answer to a read of the conversation `id` that failed, and why.
fn conversation_unread(id: &ConversationId, refusal: &Refusal) -> Response {
    xynolog_logging::error(
        "Conversation read failed",
        json!({ "component": "archivist", "conversationId": id, "error": refusal.message }),
    );
    error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

async fn conversation(
    State(surface): Shared,
    Path(conversation_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let not_found = || {
        error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_conversation_read_not_found(),
        )
    };
    let Ok(id) = ConversationId::new(conversation_id) else {
        return not_found();
    };
    match browse::conversation(&surface.archivist, &id) {
        Ok(Some(conversation)) => json_reply(StatusCode::OK, &conversation),
        Ok(None) => not_found(),
        Err(refusal) => conversation_unread(&id, &refusal),
    }
}

async fn conversation_run(
    State(surface): Shared,
    Path((conversation_id, run_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let not_found = |message: String| error(StatusCode::NOT_FOUND, &message);
    let Ok(id) = ConversationId::new(conversation_id) else {
        return not_found(archivist_messages_http_run_read_no_conversation());
    };
    let read = match RunId::new(run_id) {
        Ok(run_id) => browse::conversation_run(&surface.archivist, &id, &run_id),
        // No run has it, and the conversation may not be there either.
        Err(_) => browse::conversation(&surface.archivist, &id).map(|found| match found {
            Some(_) => RunRead::NoRun,
            None => RunRead::NoConversation,
        }),
    };
    match read {
        Ok(RunRead::Run(run)) => json_reply(StatusCode::OK, &run),
        Ok(RunRead::NoRun) => not_found(archivist_messages_http_run_read_not_found()),
        Ok(RunRead::NoConversation) => {
            not_found(archivist_messages_http_run_read_no_conversation())
        }
        Err(refusal) => conversation_unread(&id, &refusal),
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
    content::named_by([principal, key])
}

/// What an upload says of `member`, as a command holds it: nothing where it
/// has no part of that name, nor where a part that is text is blank. A part
/// sent as JSON that is not what the member is refuses the upload, by the
/// member's name. Every member of `ResourceUpload` is named here, so one that
/// Protocol adds does not compile until it is read.
fn stated(
    fields: &HashMap<String, String>,
    member: ResourceUploadField,
) -> Result<Option<Value>, String> {
    let name = member.name();
    let Some(sent) = fields.get(name) else {
        return Ok(None);
    };
    let text = || (!sent.is_empty()).then_some(sent);
    let json = || serde_json::from_str::<Value>(sent).map_err(|_| format!("{name} is not JSON"));
    match member {
        // Their bytes are stored, and the record holds their checksums.
        ResourceUploadField::File | ResourceUploadField::Representation => Ok(None),
        // What it says is recorded of each further file by itself.
        ResourceUploadField::RepresentationFields => Ok(None),
        ResourceUploadField::Name
        | ResourceUploadField::Format
        | ResourceUploadField::StorageUri
        | ResourceUploadField::Language
        | ResourceUploadField::SourceAnnotationId
        | ResourceUploadField::SourceResourceId
        | ResourceUploadField::GenerationPrompt
        | ResourceUploadField::JobId
        | ResourceUploadField::CloneToken => Ok(text().map(|text| json!(text))),
        ResourceUploadField::IsDraft | ResourceUploadField::ArchiveOriginal => {
            Ok(text().map(|text| json!(text == "true")))
        }
        ResourceUploadField::EntityTypes => {
            let names = json()?;
            if !names
                .as_array()
                .is_some_and(|names| names.iter().all(Value::is_string))
            {
                return Err(format!("{name} is not a JSON array of names"));
            }
            Ok(Some(names))
        }
        ResourceUploadField::Instrument => said_made_with(sent).map(|said| Some(json!(said))),
        ResourceUploadField::OriginatedFrom => {
            let origin = json()?;
            match xynolog_core::spec::problems("ResourceOrigin", &origin) {
                Some(_) => Err(format!("{name} is not a ResourceOrigin")),
                None => Ok(Some(origin)),
            }
        }
    }
}

/// The command an upload's fields make: a copy when they carry a clone
/// token, a new resource otherwise.
fn recording(
    fields: &HashMap<String, String>,
    principal: &str,
    roles: Vec<String>,
) -> Result<(bool, Object), String> {
    let copies = stated(fields, ResourceUploadField::CloneToken)?.is_some();
    let mut command = Object::new();
    command.insert("_userId".into(), json!(principal));
    if !copies && !roles.is_empty() {
        command.insert("_roles".into(), json!(roles));
    }
    let mut source = Object::new();
    for member in ResourceUploadField::ALL {
        let read = match member {
            ResourceUploadField::Name
            | ResourceUploadField::Format
            | ResourceUploadField::StorageUri
            | ResourceUploadField::Instrument => true,
            ResourceUploadField::CloneToken | ResourceUploadField::ArchiveOriginal => copies,
            _ => !copies,
        };
        if !read {
            continue;
        }
        let Some(value) = stated(fields, member)? else {
            continue;
        };
        match member {
            ResourceUploadField::CloneToken => command.insert("token".into(), value),
            ResourceUploadField::SourceResourceId => source.insert("resourceId".into(), value),
            ResourceUploadField::SourceAnnotationId => source.insert("annotationId".into(), value),
            _ => command.insert(member.name().into(), value),
        };
    }
    if !source.is_empty() {
        command.insert("generatedFrom".into(), Value::Object(source));
    }
    Ok((copies, command))
}

/// The words an upload's route refuses with, where each route has its own.
struct UploadRefusals {
    unattributed: fn() -> String,
    not_multipart: fn() -> String,
}

/// An upload from an admitted caller, its body taken whole and not yet read.
struct Attributed {
    /// Who the gateway says it is from.
    principal: String,
    request: Request,
}

/// The header `name` of a request, with no space around it: nothing where it
/// is not there or is not text.
fn header_text(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

impl Attributed {
    /// Take an upload. The whole body is taken before anything is answered:
    /// a caller still sending when the answer closes the connection reads no
    /// answer.
    async fn take(
        surface: &Surface,
        request: Request,
        refusals: &UploadRefusals,
    ) -> Result<Attributed, Box<Response>> {
        let refused = |message: String| Err(Box::new(bad(message)));
        let (parts, body) = request.into_parts();
        let Ok(body) = axum::body::to_bytes(body, usize::MAX).await else {
            return refused((refusals.not_multipart)());
        };
        let headers = parts.headers.clone();
        let request = Request::from_parts(parts, Body::from(body));
        if let Some(refusal) = refusal(surface, &headers).await {
            return Err(Box::new(refusal));
        }
        let principal = header_text(&headers, "xynolog-principal");
        if principal.is_empty() {
            return refused((refusals.unattributed)());
        }
        Ok(Attributed { principal, request })
    }
}

/// An upload of a resource or of one more file of one, which its caller names
/// by a key.
struct Sent {
    /// Who the gateway says it is from.
    principal: String,
    /// The roles they hold.
    roles: Vec<String>,
    key: String,
    request: Request,
}

impl Sent {
    async fn take(
        surface: &Surface,
        request: Request,
        lengths: &RangeInclusive<usize>,
        refusals: &UploadRefusals,
    ) -> Result<Sent, Box<Response>> {
        let refused = |message: String| Err(Box::new(bad(message)));
        let Attributed { principal, request } =
            Attributed::take(surface, request, refusals).await?;
        let headers = request.headers();
        let Some(key) = headers.get("idempotency-key") else {
            return refused(
                "Idempotency-Key is required: it names the upload on every attempt at it".into(),
            );
        };
        let Ok(key) = key.to_str() else {
            return refused(
                "The Idempotency-Key is not text: only visible ASCII characters".into(),
            );
        };
        if !lengths.contains(&key.chars().count()) {
            return refused(format!(
                "The Idempotency-Key must be {} to {} characters",
                lengths.start(),
                lengths.end()
            ));
        }
        let roles = header_text(headers, "xynolog-roles")
            .split(',')
            .map(str::trim)
            .filter(|role| !role.is_empty())
            .map(str::to_owned)
            .collect();
        let key = key.to_owned();
        Ok(Sent {
            principal,
            roles,
            key,
            request,
        })
    }
}

/// The part an upload's file is, on either route.
const FILE: &str = ResourceUploadField::File.name();
/// The part each further file of a resource's upload is.
const FURTHER: &str = ResourceUploadField::Representation.name();

/// An upload's multipart form: its fields, a blank one too, its file, and its
/// further files in their order.
#[derive(Default)]
struct Form {
    fields: HashMap<String, String>,
    file: Option<Bytes>,
    further: Vec<Bytes>,
}

impl Form {
    /// None for a body that is not multipart/form-data.
    async fn read(request: Request) -> Option<Form> {
        let mut parts = Multipart::from_request(request, &()).await.ok()?;
        let mut form = Form::default();
        while let Some(part) = parts.next_field().await.ok()? {
            let name = part.name().unwrap_or_default().to_owned();
            let is_file = part.file_name().is_some();
            let bytes = part.bytes().await.ok()?;
            match name.as_str() {
                FILE if is_file => form.file = Some(bytes),
                FURTHER if is_file => form.further.push(bytes),
                _ => {
                    form.fields
                        .insert(name, String::from_utf8_lossy(&bytes).into_owned());
                }
            }
        }
        Some(form)
    }

    /// The form as its schema reads it: a field left blank is not sent.
    fn as_an_object(&self) -> Object {
        let mut form: Object = self
            .fields
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| (name.clone(), json!(value)))
            .collect();
        // A field of that name is no file. Of the file itself, whose bytes are
        // not text, the schema is asked only whether it is there.
        form.remove(FILE);
        if self.file.is_some() {
            form.insert(FILE.into(), json!(""));
        }
        form
    }

    /// The file and the fields, of a form that is what `schema` says; or else
    /// what the schema refuses.
    fn held_to(self, schema: &str) -> Result<(Bytes, HashMap<String, String>), String> {
        let form = Value::Object(self.as_an_object());
        if let Some(problems) = xynolog_core::spec::problems(schema, &form) {
            return Err(problems);
        }
        let file = self.file.expect("an upload's schema requires its file");
        Ok((file, self.fields))
    }
}

/// The files an upload brings beside the display, each as its place in
/// `representationFields` says it is.
fn additions(
    archivist: &Archivist,
    fields: Option<&String>,
    further: Vec<Bytes>,
) -> Result<Vec<Addition>, Unaddable> {
    let described = match fields {
        None => Vec::new(),
        Some(fields) => match serde_json::from_str::<Value>(fields) {
            Ok(Value::Array(described)) => described,
            _ => return Err(Unaddable::Fields("not a JSON array".into())),
        },
    };
    if described.len() != further.len() {
        return Err(Unaddable::Fields(format!(
            "it describes {} files, and the upload has {} representation parts",
            described.len(),
            further.len()
        )));
    }
    described
        .iter()
        .zip(further)
        .map(|(fields, bytes)| Addition::new(archivist, fields, bytes))
        .collect()
}

/// The refusal of a whole upload for one of its files.
fn upload_unaddable(why: Unaddable) -> Response {
    match why {
        Unaddable::Fields(problems) => bad(format!("representationFields: {problems}")),
        Unaddable::MediaType(base) => bad(archivist_messages_http_upload_unsupported_media(&base)),
        Unaddable::NoPlace(refusal) => bad(archivist_messages_http_upload_place_invalid(&refusal)),
        Unaddable::Taken(uri) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_upload_place_taken(&uri),
        ),
        Unaddable::Empty(uri) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_upload_place_empty(&uri),
        ),
        Unaddable::Failed(refusal) => upload_refused(&refusal),
    }
}

fn upload_refused(refusal: &Refusal) -> Response {
    xynolog_logging::warn(
        "Upload not recorded",
        json!({ "component": "archivist", "error": refusal.message }),
    );
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        &archivist_messages_http_upload_refused(&refusal.message),
    )
}

async fn upload(State(surface): Shared, request: Request) -> Response {
    let refusals = UploadRefusals {
        unattributed: archivist_messages_http_upload_unattributed,
        not_multipart: archivist_messages_http_upload_not_multipart,
    };
    match Sent::take(&surface, request, &surface.limits.upload_key, &refusals).await {
        Ok(sent) => recorded(&surface.archivist, sent).await,
        Err(answer) => *answer,
    }
}

/// Record the resource an upload is, and answer it.
async fn recorded(archivist: &Archivist, sent: Sent) -> Response {
    let Some(mut form) = Form::read(sent.request).await else {
        return bad(archivist_messages_http_upload_not_multipart());
    };
    let further = std::mem::take(&mut form.further);
    let (file, fields) = match form.held_to("ResourceUpload") {
        Ok(held) => held,
        Err(problems) => return bad(problems),
    };
    let base = base_media_type(&fields[ResourceUploadField::Format.name()]);
    if capabilities_of(&base).is_none() {
        return bad(archivist_messages_http_upload_unsupported_media(&base));
    }
    let shown_at = &fields[ResourceUploadField::StorageUri.name()];
    let shown = match archivist.content.place_sent(shown_at) {
        Ok(place) => place,
        Err(why) => return bad(archivist_messages_http_upload_place_invalid(&why)),
    };
    let (is_clone, mut command) = match recording(&fields, &sent.principal, sent.roles) {
        Ok(recording) => recording,
        Err(why) => return bad(why),
    };
    let checksum = tokio::task::block_in_place(|| content::checksum(&file));
    command.insert("contentChecksum".into(), json!(checksum));
    command.insert("byteSize".into(), json!(file.len()));
    let described = fields.get(ResourceUploadField::RepresentationFields.name());
    let additions = match additions(archivist, described, further) {
        Ok(additions) => additions,
        Err(why) => return upload_unaddable(why),
    };

    // The key names the resource, so an upload sent again finds the one its
    // first attempt recorded, and is held to it before anything is stored.
    let resource_id = keyed_id(&sent.principal, &sent.key);
    let _resource = archivist.resources.hold(&resource_id).await;
    let _places = archivist
        .places
        .hold_all(
            additions
                .iter()
                .map(Addition::place)
                .chain([&shown])
                .map(Place::key)
                .collect(),
        )
        .await;
    // One with further files takes its files out again when it is refused. So
    // does one that makes a copy: its clone token may be spent or run out until
    // the copy is recorded, and without it nothing records the file.
    let (_shared, alone) = match additions.is_empty() && !is_clone {
        true => (Some(archivist.files.read().await), None),
        false => (None, Some(archivist.files.write().await)),
    };
    let made_by_this_upload: Result<bool, Unaddable> = async {
        let made = archivist.events(&resource_id)?.into_iter().next();
        if let Some(made) = &made
            && !commands::repeats(archivist, &command, is_clone, made)?
        {
            return Ok(false);
        }
        let is_made = made.is_some();
        if !is_made {
            // A file stored for what is refused then would keep its place.
            commands::refuse_unrecordable(archivist, &command, is_clone)?;
        }
        let view = tokio::task::block_in_place(|| archivist.record().view(&resource_id))?;
        let display = SentFile {
            uri: shown_at.clone(),
            place: shown,
            checksum,
            bytes: file,
        };
        let brought = bring(archivist, is_made, view.as_ref(), display, additions).await?;
        if !is_made {
            let created = if is_clone {
                commands::clone_create(archivist, &command, &resource_id)
                    .await
                    .map(drop)
            } else {
                commands::yield_create(archivist, &command, &resource_id)
                    .await
                    .map(drop)
            };
            if let Err(why) = created {
                // Its event may be in the log, and what follows it have failed.
                // And an upload that shares the tree's files cannot tell that
                // nobody has recorded its own. Sent again, it records what it
                // left.
                let recorded = archivist.events(&resource_id);
                if alone.is_some() && recorded.is_ok_and(|events| events.is_empty()) {
                    brought.take_back(archivist).await;
                }
                return Err(why.into());
            }
        }
        // It is not refused any more, and takes nothing out.
        let _shared = alone.map(RwLockWriteGuard::downgrade);
        for file in brought.further {
            file.record(archivist, &sent.principal, &resource_id)
                .await?;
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
        Err(why) => upload_unaddable(why),
    }
}

/// The refusal of a file added to a resource.
fn unaddable(why: Unaddable) -> Response {
    match why {
        Unaddable::Fields(problems) => bad(problems),
        Unaddable::MediaType(base) => bad(
            archivist_messages_http_representation_unsupported_media(&base),
        ),
        Unaddable::NoPlace(refusal) => bad(archivist_messages_http_representation_place_invalid(
            &refusal,
        )),
        Unaddable::Taken(uri) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_representation_place_taken(&uri),
        ),
        Unaddable::Empty(uri) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_representation_place_empty(&uri),
        ),
        Unaddable::Failed(refusal) => {
            xynolog_logging::warn(
                "Representation not added",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_representation_refused(&refusal.message),
            )
        }
    }
}

async fn add_representation(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    request: Request,
) -> Response {
    let refusals = UploadRefusals {
        unattributed: archivist_messages_http_representation_unattributed,
        not_multipart: archivist_messages_http_representation_not_multipart,
    };
    let lengths = &surface.limits.representation_key;
    match Sent::take(&surface, request, lengths, &refusals).await {
        Ok(sent) => added(&surface.archivist, &resource_id, sent).await,
        Err(answer) => *answer,
    }
}

/// Add the file an upload brings to a resource, and answer what it holds.
async fn added(archivist: &Archivist, resource_id: &str, sent: Sent) -> Response {
    let no_resource = || {
        error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_representation_no_resource(),
        )
    };
    if !ids::is_safe(resource_id) {
        return no_resource();
    }
    let _resource = archivist.resources.hold(resource_id).await;
    let view = match archivist.held_view(resource_id) {
        Ok(Some(view)) => view,
        Ok(None) => return no_resource(),
        Err(refusal) => return unaddable(refusal.into()),
    };
    let Some(form) = Form::read(sent.request).await else {
        return bad(archivist_messages_http_representation_not_multipart());
    };
    let (file, mut fields) = match form.held_to("RepresentationUpload") {
        Ok(held) => held,
        Err(problems) => return bad(problems),
    };
    // A text left blank is as one not sent. A blank instrument is kept, and refused: it is no list.
    let instrument = RepresentationUploadField::Instrument.name();
    fields.retain(|name, value| name == instrument || !value.is_empty());
    let addition = match Addition::new(archivist, &json!(fields), file) {
        Ok(addition) => addition,
        Err(why) => return unaddable(why),
    };
    let _place = archivist.places.hold(addition.place().key()).await;
    let _files = archivist.files.read().await;
    match add(archivist, &sent.principal, resource_id, &view, addition).await {
        Ok(representation) => json_reply(
            StatusCode::OK,
            &AddRepresentationResponse { representation },
        ),
        Err(why) => unaddable(why),
    }
}

async fn put_message(
    State(surface): Shared,
    Path((conversation_id, turn_id)): Path<(String, String)>,
    request: Request,
) -> Response {
    let refusals = UploadRefusals {
        unattributed: archivist_messages_http_message_unattributed,
        not_multipart: archivist_messages_http_message_not_multipart,
    };
    match Attributed::take(&surface, request, &refusals).await {
        Ok(sent) => said(&surface.archivist, &conversation_id, &turn_id, sent).await,
        Err(answer) => *answer,
    }
}

/// Add the message an upload is to a conversation, as the turn it names, and
/// answer the message's resource.
async fn said(
    archivist: &Archivist,
    conversation_id: &str,
    turn_id: &str,
    sent: Attributed,
) -> Response {
    let Some(form) = Form::read(sent.request).await else {
        return bad(archivist_messages_http_message_not_multipart());
    };
    let stated = Value::Object(form.as_an_object());
    let (bytes, fields) = match form.held_to("MessageUpload") {
        Ok(held) => held,
        Err(problems) => return bad(problems),
    };
    let MessageUpload {
        name,
        file: _,
        format,
        prior_turn_id,
        run_id,
        // A blank one is refused: it is no list.
        instrument: _,
    } = match xynolog::read_as(stated) {
        Ok(stated) => stated,
        Err(problems) => return bad(problems),
    };
    let instrument = fields.get(MessageUploadField::Instrument.name());
    let instrument = match instrument.map(|sent| said_made_with(sent)).transpose() {
        Ok(instrument) => instrument,
        Err(why) => return bad(why),
    };
    let base = base_media_type(&format);
    if capabilities_of(&base).is_none() {
        return bad(archivist_messages_http_message_unsupported_media(&base));
    }
    let not_an_id = |name| bad(archivist_messages_http_message_not_an_id(name));
    let Ok(conversation_id) = ConversationId::new(conversation_id) else {
        return not_an_id("conversationId");
    };
    let Ok(turn_id) = TurnId::new(turn_id) else {
        return not_an_id("turnId");
    };
    let message = Message {
        conversation_id,
        turn_id: turn_id.clone(),
        prior_turn_id,
        run_id,
        name,
        format: ContentFormat(format),
        bytes,
        instrument,
    };
    match conversations::put_message(archivist, &sent.principal, message).await {
        Ok(resource_id) => json_reply(StatusCode::OK, &CreateResourceResponse { resource_id }),
        Err(NotAdded::Another) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &archivist_messages_http_message_another(&turn_id),
        ),
        Err(NotAdded::Misplaced(refusal)) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_message_misplaced(&refusal.message),
        ),
        Err(NotAdded::Failed(refusal)) => {
            xynolog_logging::warn(
                "Message not added",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_message_refused(&refusal.message),
            )
        }
    }
}

async fn put_given_text(State(surface): Shared, request: Request) -> Response {
    let refusals = UploadRefusals {
        unattributed: archivist_messages_http_given_unattributed,
        not_multipart: archivist_messages_http_given_not_multipart,
    };
    match Attributed::take(&surface, request, &refusals).await {
        Ok(sent) => given(&surface.archivist, sent).await,
        Err(answer) => *answer,
    }
}

/// Keep the text an upload is, and answer the resource that holds it.
async fn given(archivist: &Archivist, sent: Attributed) -> Response {
    let Some(form) = Form::read(sent.request).await else {
        return bad(archivist_messages_http_given_not_multipart());
    };
    let stated = Value::Object(form.as_an_object());
    let bytes = match form.held_to("GivenTextUpload") {
        Ok((bytes, _)) => bytes,
        Err(problems) => return bad(problems),
    };
    let GivenTextUpload { made_as, file: _ } = match xynolog::read_as(stated) {
        Ok(stated) => stated,
        Err(problems) => return bad(problems),
    };
    let text = match GivenText::of(made_as, bytes) {
        Ok(text) => text,
        Err(NoText::Unread) => return bad(archivist_messages_http_given_no_text()),
        Err(NoText::NotJson) => return bad(archivist_messages_http_given_not_json()),
    };
    match conversations::keep_given_text(archivist, &sent.principal, text).await {
        Ok(resource_id) => json_reply(StatusCode::OK, &CreateResourceResponse { resource_id }),
        Err(NotKept::MadeOtherwise(made_as)) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &archivist_messages_http_given_made_otherwise(made_as.as_str()),
        ),
        Err(NotKept::Failed(refusal)) => {
            xynolog_logging::warn(
                "Given text not kept",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_given_refused(&refusal.message),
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
        .route("/events/resources/{resourceId}", get(resource_events))
        .route("/events/vocabulary", get(vocabulary_events))
        .route("/events/principals/{principalDid}", get(principal_events))
        .route(
            "/events/conversations/{conversationId}",
            get(conversation_events),
        )
        .route("/resources", post(upload))
        .route("/resources/{id}/representations", post(add_representation))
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
        .route("/conversations/{conversationId}", get(conversation))
        .route(
            "/conversations/{conversationId}/runs/{runId}",
            get(conversation_run),
        )
        .route(
            "/conversations/{conversationId}/turns/{turnId}",
            put(put_message),
        )
        .route("/given-texts", post(put_given_text))
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .layer(DefaultBodyLimit::disable())
        .with_state(surface)
}

#[cfg(test)]
mod tests;
