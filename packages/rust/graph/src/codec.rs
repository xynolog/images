//! The graph's two codecs: how an annotation and a resource become the
//! properties of a node, and how a node is read back.
//!
//! Every store keeps its own dialect: Cypher sets a map on a node, Gremlin
//! chains properties, the memory store holds a map. What none of them owns
//! is the shape: which properties a node has and what each is called, which
//! are required, how a selector is written, and how a body is read back from
//! tag edges and a link. That is decided here, once, and Protocol's
//! `specs/src/graph/codec-cases.json` holds every implementation of the
//! codecs to one answer: `tests/codec_cases.rs` runs it.
//!
//! The graph is a projection and not a copy of the record: it holds of an
//! annotation and of a resource what its queries need and nothing else. The
//! codecs make nothing up. Absence is stored as absence and read back as
//! absence, and a node that lacks a required property is refused by that
//! property's name.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::{Map, Value};
use xynolog::types::{Annotation, AnnotationId, ResourceDescriptor, ResourceId};

/// Which of the two codecs refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Annotation,
    Resource,
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Codec::Annotation => "Annotation",
            Codec::Resource => "Resource",
        })
    }
}

/// Why a codec refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    /// The record or the node lacks what the graph must hold of it, by the
    /// field's name. No id where what lacks one is the id.
    Missing {
        codec: Codec,
        id: Option<String>,
        field: &'static str,
    },
    /// A resource's node holds as something other than text a property that
    /// is text.
    NotText { id: String, field: &'static str },
    /// An update that would move an annotation to another resource: an
    /// annotation belongs to the one it was made on for good.
    Moved {
        annotation_id: AnnotationId,
        from: ResourceId,
        to: ResourceId,
    },
    /// What a node or an update makes is no annotation or resource of the
    /// protocol's, as its reader says.
    Malformed {
        codec: Codec,
        id: String,
        said: String,
    },
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodecError::Missing {
                codec,
                id: Some(id),
                field,
            } => write!(f, "{codec} {id} missing required field: {field}"),
            CodecError::Missing {
                codec,
                id: None,
                field,
            } => write!(f, "{codec} missing required field: {field}"),
            CodecError::NotText { id, field } => {
                write!(
                    f,
                    "Resource {id} holds {field} as something that is not text"
                )
            }
            CodecError::Moved {
                annotation_id,
                from,
                to,
            } => write!(
                f,
                "Annotation {annotation_id} belongs to {from}; an update cannot move it to {to}"
            ),
            CodecError::Malformed { codec, id, said } => {
                write!(f, "{codec} {id} is not one the protocol states: {said}")
            }
        }
    }
}

impl std::error::Error for CodecError {}

/// An annotation's properties, each by the codec's name, as the text a
/// store keeps. Its entity tags are not among them: those are edges, which a
/// store writes. Refused for an annotation with no creator: the graph holds
/// who an annotation is by, and makes no one up.
pub fn encode_annotation(annotation: &Annotation) -> Result<BTreeMap<String, String>, CodecError> {
    todo!("{annotation:?}")
}

/// The annotation a node and its tag edges are: the node's `properties`,
/// and the names its tag edges lead to, in whatever order a store answers
/// them.
pub fn decode_annotation<T: AsRef<str>>(
    properties: &BTreeMap<String, String>,
    tags: &[T],
) -> Result<Annotation, CodecError> {
    todo!("{properties:?} {}", tags.len())
}

/// What the graph is to hold of an annotation: the codec's own statement of
/// it, by way of both its halves.
pub fn intended_graph_annotation(annotation: &Annotation) -> Result<Annotation, CodecError> {
    todo!("{annotation:?}")
}

/// The annotation an update leaves, as the graph is to hold it.
pub fn updated_annotation(
    current: &Annotation,
    updates: &Map<String, Value>,
) -> Result<Annotation, CodecError> {
    todo!("{current:?} {updates:?}")
}

/// A resource's properties, each by the codec's name.
pub fn encode_resource(resource: &ResourceDescriptor) -> Result<Map<String, Value>, CodecError> {
    todo!("{resource:?}")
}

/// The resource a node is.
pub fn decode_resource(properties: &Map<String, Value>) -> Result<ResourceDescriptor, CodecError> {
    todo!("{properties:?}")
}
