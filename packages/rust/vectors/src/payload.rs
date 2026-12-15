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
    todo!("{resource_id} {chunk_index}")
}

/// The key of an annotation's point: its id.
pub fn annotation_key(annotation_id: &AnnotationId) -> String {
    todo!("{annotation_id}")
}

/// The id a point is kept under: the MD5 of the key's UTF-8 bytes, in a
/// UUID's groups, with no bit changed to mark a version or a variant.
pub fn qdrant_id(key: &str) -> String {
    todo!("{key}")
}

/// The payload of one chunk's point.
pub fn chunk_payload(
    resource_id: &ResourceId,
    chunk: &EmbeddingChunk,
    content_checksum: &str,
    media_type: &str,
    entity_types: &[String],
    machine_read: bool,
) -> Map<String, Value> {
    todo!("{resource_id} {chunk:?} {content_checksum} {media_type} {entity_types:?} {machine_read}")
}

/// The payload of an annotation's point.
pub fn annotation_payload(annotation: &AnnotationPayload) -> Map<String, Value> {
    todo!("{annotation:?}")
}

/// The resource a point is of; `None` for a payload that names none.
pub fn resource_of(payload: &Map<String, Value>) -> Result<Option<ResourceId>, InvalidIdentifier> {
    todo!("{payload:?}")
}

/// The annotation a point is of; `None` for a payload that names none.
pub fn annotation_of(
    payload: &Map<String, Value>,
) -> Result<Option<AnnotationId>, InvalidIdentifier> {
    todo!("{payload:?}")
}

/// What a point's payload says of its resource as a whole.
pub fn stamp_of(payload: &Map<String, Value>) -> ResourceStamp {
    todo!("{payload:?}")
}

/// What a point's payload says of its annotation, without its text.
pub fn annotation_stamp_of(
    payload: &Map<String, Value>,
) -> Result<AnnotationStamp, InvalidIdentifier> {
    todo!("{payload:?}")
}

/// What a search answers of a point.
pub fn result_of(
    payload: &Map<String, Value>,
    score: f64,
) -> Result<VectorSearchResult, StoreError> {
    todo!("{payload:?} {score}")
}
