//! What a point of the index is: the key it is kept under, its payload, and
//! how a stamp and a search result are read from a payload.
//!
//! A point one implementation wrote is read by another, so this is stated
//! once and every store goes through it. Protocol's
//! `specs/src/vectors/payload-cases.json` holds it, and this crate's tests
//! run that table.
//!
//! A payload has the members named here and no other. `machineRead` is
//! `true` on a point whose text was read from pixels, and is not there
//! otherwise: it is never `false`.

use md5::{Digest, Md5};
use serde_json::{Map, Value};
use xynolog::types::{AnnotationId, InvalidIdentifier, ResourceId};

use crate::store::{
    AnnotationPayload, AnnotationStamp, EmbeddingChunk, ResourceStamp, StoreError,
    VectorSearchResult,
};

/// The members of a payload a resource's stamp is read from, and the one
/// that says whose stamp it is.
pub const STAMP_MEMBERS: [&str; 5] = [
    "resourceId",
    "contentChecksum",
    "mediaType",
    "entityTypes",
    "machineRead",
];

/// The members of a payload an annotation's stamp is read from, and the one
/// that says whose stamp it is.
pub const ANNOTATION_STAMP_MEMBERS: [&str; 3] = ["annotationId", "resourceId", "entityTypes"];

/// The key of a chunk's point: the resource's id, a hyphen, and the chunk's
/// index in decimal digits.
pub fn chunk_key(resource_id: &ResourceId, chunk_index: u32) -> String {
    format!("{}-{chunk_index}", resource_id.as_str())
}

/// The key of an annotation's point: its id.
pub fn annotation_key(annotation_id: &AnnotationId) -> String {
    annotation_id.as_str().to_owned()
}

/// The id a point is kept under, which Qdrant needs to be a UUID or a whole
/// number. It is the MD5 of the key's UTF-8 bytes, written in a UUID's
/// groups with no bit changed to mark a version or a variant: so it is no
/// version of UUID, and a v3 or v5 UUID of the key is another id.
pub fn qdrant_id(key: &str) -> String {
    let digits = lower_hex(&Md5::digest(key.as_bytes()));
    format!(
        "{}-{}-{}-{}-{}",
        &digits[..8],
        &digits[8..12],
        &digits[12..16],
        &digits[16..20],
        &digits[20..]
    )
}

/// `bytes` in lower-case hexadecimal digits, two to a byte.
pub fn lower_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut written = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        written.push(char::from(DIGITS[usize::from(byte >> 4)]));
        written.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    written
}

/// The payload of one chunk's point. The entity types are carried in the
/// order given, and the checksum and the media type as they are given.
pub fn chunk_payload(
    resource_id: &ResourceId,
    chunk: &EmbeddingChunk,
    content_checksum: &str,
    media_type: &str,
    entity_types: &[String],
    machine_read: bool,
) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("resourceId".into(), Value::from(resource_id.as_str()));
    payload.insert("chunkIndex".into(), Value::from(chunk.chunk_index));
    payload.insert("text".into(), Value::from(chunk.text.as_str()));
    payload.insert("contentChecksum".into(), Value::from(content_checksum));
    payload.insert("mediaType".into(), Value::from(media_type));
    payload.insert("entityTypes".into(), Value::from(entity_types.to_vec()));
    if machine_read {
        payload.insert("machineRead".into(), Value::Bool(true));
    }
    payload
}

/// The payload of an annotation's point. The text it quotes is its `text`,
/// as a chunk's is.
pub fn annotation_payload(annotation: &AnnotationPayload) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert(
        "annotationId".into(),
        Value::from(annotation.annotation_id.as_str()),
    );
    payload.insert(
        "resourceId".into(),
        Value::from(annotation.resource_id.as_str()),
    );
    payload.insert(
        "motivation".into(),
        Value::from(annotation.motivation.as_str()),
    );
    payload.insert(
        "entityTypes".into(),
        Value::from(annotation.entity_types.clone()),
    );
    payload.insert("text".into(), Value::from(annotation.exact_text.as_str()));
    if annotation.machine_read {
        payload.insert("machineRead".into(), Value::Bool(true));
    }
    payload
}

/// The resource a point is of; `None` for a payload that names none, which
/// is no resource's point. A name that is no resource's id is refused.
pub fn resource_of(payload: &Map<String, Value>) -> Result<Option<ResourceId>, InvalidIdentifier> {
    match payload.get("resourceId") {
        Some(Value::String(named)) => ResourceId::new(named.as_str()).map(Some),
        _ => Ok(None),
    }
}

/// The annotation a point is of; `None` for a payload that names none, as a
/// chunk's does not. A name that is no annotation's id is refused.
pub fn annotation_of(
    payload: &Map<String, Value>,
) -> Result<Option<AnnotationId>, InvalidIdentifier> {
    match payload.get("annotationId") {
        Some(Value::String(named)) => AnnotationId::new(named.as_str()).map(Some),
        _ => Ok(None),
    }
}

/// The entity types a payload states, in its order; `None` for a payload
/// that states none. An item that is no string is passed over.
fn entity_types(payload: &Map<String, Value>) -> Option<Vec<String>> {
    match payload.get("entityTypes") {
        Some(Value::Array(stated)) => Some(
            stated
                .iter()
                .filter_map(|entity_type| entity_type.as_str().map(str::to_owned))
                .collect(),
        ),
        _ => None,
    }
}

/// Whether a payload marks its text as read from pixels.
fn machine_read(payload: &Map<String, Value>) -> bool {
    payload.get("machineRead") == Some(&Value::Bool(true))
}

/// The text member of a payload, where it is a string.
fn member(payload: &Map<String, Value>, name: &str) -> Option<String> {
    payload.get(name).and_then(Value::as_str).map(str::to_owned)
}

/// What a point's payload says of its resource as a whole; the chunk's
/// index and its text are no part of it. A payload with no checksum gives a
/// stamp with none, as one with no media type does, and one with no entity
/// types gives an empty list of them.
pub fn stamp_of(payload: &Map<String, Value>) -> ResourceStamp {
    ResourceStamp {
        content_checksum: member(payload, "contentChecksum"),
        media_type: member(payload, "mediaType"),
        entity_types: entity_types(payload).unwrap_or_default(),
        machine_read: machine_read(payload),
    }
}

/// What a point's payload says of its annotation, without its text: the
/// resource it is on, and its entity types. A payload that names no
/// resource gives a stamp with none, and one with no entity types gives an
/// empty list of them.
pub fn annotation_stamp_of(
    payload: &Map<String, Value>,
) -> Result<AnnotationStamp, InvalidIdentifier> {
    Ok(AnnotationStamp {
        resource_id: resource_of(payload)?,
        entity_types: entity_types(payload).unwrap_or_default(),
    })
}

/// What a search answers of a point: the score the search gave it, and what
/// its payload says. A result says neither which chunk it is, nor the
/// checksum, nor the media type, nor an annotation's motivation. A payload
/// that names no resource, or has no text, is refused: a search has nothing
/// to answer of such a point.
pub fn result_of(
    payload: &Map<String, Value>,
    score: f64,
) -> Result<VectorSearchResult, StoreError> {
    let refused = |invalid: InvalidIdentifier| StoreError::Payload(invalid.to_string());
    let Some(resource_id) = resource_of(payload).map_err(refused)? else {
        return Err(StoreError::Payload(
            "a point's payload names no resource".into(),
        ));
    };
    let Some(text) = member(payload, "text") else {
        return Err(StoreError::Payload(format!(
            "a point of {} has a payload with no text",
            resource_id.as_str()
        )));
    };
    Ok(VectorSearchResult {
        score,
        resource_id,
        text,
        annotation_id: annotation_of(payload).map_err(refused)?,
        entity_types: entity_types(payload),
        machine_read: machine_read(payload),
    })
}
