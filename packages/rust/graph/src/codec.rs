//! The graph's codecs: how an annotation, a resource, a conversation and a
//! turn of one become the properties of a node, and how a node is read back.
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
use std::str::FromStr;

use serde::Serialize;
use serde_json::{Map, Value, json};
use xynolog::annotations::{body_source, entity_types, exact_text, target_selector, target_source};
use xynolog::read_as;
use xynolog::resources::{primary_representation, resource_entity_types};
use xynolog::types::{
    Agent, AgentPerson, AgentSoftware, Annotation, AnnotationId, ConversationId, Motivation,
    OneOrMoreAgents, RepresentationRel, ResourceDescriptor, ResourceId, TurnId,
};

use crate::store::{GraphConversation, GraphTurn};

/// Which of the codecs refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Annotation,
    Resource,
    Conversation,
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Codec::Annotation => "Annotation",
            Codec::Resource => "Resource",
            Codec::Conversation => "Conversation",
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
    /// What a node or an update makes is no annotation, resource or
    /// conversation of the protocol's, as its reader says.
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

// ── An annotation ──────────────────────────────────────────────────────

/// The stored `type`: it restates the motivation, so it is derived from it
/// here and nowhere else.
fn stored_annotation_type(motivation: Motivation) -> &'static str {
    match motivation {
        Motivation::Highlighting => "TextualBody",
        _ => "SpecificResource",
    }
}

/// A value as JSON, as the wire writes it.
fn written<T: Serialize>(value: &T, codec: Codec, id: &str) -> Result<Value, CodecError> {
    serde_json::to_value(value).map_err(|failed| CodecError::Malformed {
        codec,
        id: id.to_owned(),
        said: failed.to_string(),
    })
}

/// The value a JSON property's text is.
fn parsed(text: &str, codec: Codec, id: &str) -> Result<Value, CodecError> {
    serde_json::from_str(text).map_err(|failed| CodecError::Malformed {
        codec,
        id: id.to_owned(),
        said: failed.to_string(),
    })
}

/// Whether a value says nothing: none, false, zero, or an empty text, list
/// or object.
fn says_nothing(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(stated) => !stated,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(members) => members.is_empty(),
    }
}

/// An agent as the graph holds one, a person and software alike: who, and
/// not what they are called. An agent's name is its profile's, which a read
/// joins on and which can change: a graph that stored it would hold a copy
/// that goes stale.
fn who(agent: &Agent) -> Agent {
    match agent {
        Agent::AgentPerson(person) => AgentPerson::new(person.id.as_str()).into(),
        Agent::AgentSoftware(software) => AgentSoftware::new(software.id.as_str()).into(),
    }
}

/// An annotation's properties, each by the codec's name, as the text a
/// store keeps: a JSON one written with no spacing and nothing escaped that
/// JSON does not ask to be. Its entity tags are not among them: those are
/// edges, which a store writes. Refused for an annotation with no creator:
/// the graph holds who an annotation is by, and makes no one up.
pub fn encode_annotation(annotation: &Annotation) -> Result<BTreeMap<String, String>, CodecError> {
    let id = annotation.id.as_str();
    let Some(creator) = &annotation.creator else {
        return Err(CodecError::Missing {
            codec: Codec::Annotation,
            id: Some(id.to_owned()),
            field: "creator",
        });
    };
    let mut properties = BTreeMap::from([
        ("id".to_owned(), id.to_owned()),
        (
            "resourceId".to_owned(),
            target_source(&annotation.target).as_str().to_owned(),
        ),
        (
            "type".to_owned(),
            stored_annotation_type(annotation.motivation).to_owned(),
        ),
        (
            "motivation".to_owned(),
            annotation.motivation.as_str().to_owned(),
        ),
        (
            "creator".to_owned(),
            written(&who(creator), Codec::Annotation, id)?.to_string(),
        ),
        ("created".to_owned(), annotation.created.clone()),
    ]);
    if let Some(selector) = target_selector(&annotation.target) {
        let stored = written(selector, Codec::Annotation, id)?;
        properties.insert("selector".to_owned(), stored.to_string());
        let exact = exact_text(Some(selector));
        if !exact.is_empty() {
            // The quoted text, pulled out beside its selector.
            properties.insert("exact".to_owned(), exact.to_owned());
        }
    }
    if let Some(linked) = body_source(annotation.body.as_ref()) {
        properties.insert("source".to_owned(), linked.as_str().to_owned());
    }
    if let Some(modified) = annotation.modified.as_deref().filter(|at| !at.is_empty()) {
        properties.insert("modified".to_owned(), modified.to_owned());
    }
    if let Some(generator) = &annotation.generator {
        let stored = written(&who(generator), Codec::Annotation, id)?;
        properties.insert("generator".to_owned(), stored.to_string());
    }
    if let Some(instrument) = &annotation.instrument {
        let stored = written(instrument, Codec::Annotation, id)?;
        properties.insert("instrument".to_owned(), stored.to_string());
    }
    Ok(properties)
}

/// The annotation a node and its tag edges are: the node's `properties`,
/// and the names its tag edges lead to, in whatever order a store answers
/// them.
///
/// A store answers edges in no promised order, so the codec states one, by
/// code point: two readings of the same tags are the same annotation. The
/// body is the tags, in that order, and then the link; a tag edge with no
/// name is no tag. A selector stored as the empty object is no selector.
/// Refused by the property's name for a node that lacks one an annotation
/// needs, and as malformed for one that holds under a JSON property text that
/// is no JSON, or whose properties are no annotation the protocol states.
pub fn decode_annotation<T: AsRef<str>>(
    properties: &BTreeMap<String, String>,
    tags: &[T],
) -> Result<Annotation, CodecError> {
    let stated = |name: &str| {
        properties
            .get(name)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    };
    let Some(id) = stated("id") else {
        return Err(CodecError::Missing {
            codec: Codec::Annotation,
            id: None,
            field: "id",
        });
    };
    let required = |field: &'static str| {
        stated(field).ok_or_else(|| CodecError::Missing {
            codec: Codec::Annotation,
            id: Some(id.to_owned()),
            field,
        })
    };
    let mut target = Map::new();
    target.insert("source".to_owned(), Value::from(required("resourceId")?));
    let creator = parsed(required("creator")?, Codec::Annotation, id)?;
    let motivation = required("motivation")?;
    let created = required("created")?;
    if let Some(stored) = stated("selector") {
        let selector = parsed(stored, Codec::Annotation, id)?;
        if !says_nothing(&selector) {
            target.insert("selector".to_owned(), selector);
        }
    }
    let mut annotation = Map::new();
    annotation.insert(
        "@context".to_owned(),
        Value::from("http://www.w3.org/ns/anno.jsonld"),
    );
    annotation.insert("type".to_owned(), Value::from("Annotation"));
    annotation.insert("id".to_owned(), Value::from(id));
    annotation.insert("motivation".to_owned(), Value::from(motivation));
    annotation.insert("target".to_owned(), Value::Object(target));
    annotation.insert("creator".to_owned(), creator);
    annotation.insert("created".to_owned(), Value::from(created));

    let mut named: Vec<&str> = tags
        .iter()
        .map(AsRef::as_ref)
        .filter(|tag| !tag.is_empty())
        .collect();
    named.sort_unstable();
    let mut body: Vec<Value> = named
        .into_iter()
        .map(|tag| json!({"type": "TextualBody", "value": tag, "purpose": "tagging"}))
        .collect();
    if let Some(linked) = stated("source") {
        body.push(json!({"type": "SpecificResource", "source": linked, "purpose": "linking"}));
    }
    if !body.is_empty() {
        annotation.insert("body".to_owned(), Value::Array(body));
    }
    if let Some(modified) = stated("modified") {
        annotation.insert("modified".to_owned(), Value::from(modified));
    }
    if let Some(stored) = stated("generator") {
        let generator = parsed(stored, Codec::Annotation, id)?;
        annotation.insert("generator".to_owned(), generator);
    }
    if let Some(stored) = stated("instrument") {
        let instrument = parsed(stored, Codec::Annotation, id)?;
        annotation.insert("instrument".to_owned(), instrument);
    }
    read_as(Value::Object(annotation)).map_err(|said| CodecError::Malformed {
        codec: Codec::Annotation,
        id: id.to_owned(),
        said,
    })
}

/// What the graph is to hold of an annotation: the codec's own statement of
/// it, by way of both its halves. Whether the graph is right is answered by
/// comparing it with this, and not with the record's annotation, which holds
/// more than the graph stores.
pub fn intended_graph_annotation(annotation: &Annotation) -> Result<Annotation, CodecError> {
    decode_annotation(&encode_annotation(annotation)?, &entity_types(annotation))
}

/// The annotation an update leaves, as the graph is to hold it.
///
/// `updates` names the fields that changed, by the names the wire gives
/// them, each with what it now is. What the update leaves is the current
/// annotation with those fields replaced, and a store writes that whole:
/// its row, its tag edges and its link. A body updated to the empty list is
/// no body. The id stays the one the annotation was made under. An
/// annotation belongs to one resource for good: an update that names
/// another is refused.
pub fn updated_annotation(
    current: &Annotation,
    updates: &Map<String, Value>,
) -> Result<Annotation, CodecError> {
    let id = current.id.as_str();
    let Value::Object(mut replaced) = written(current, Codec::Annotation, id)? else {
        return Err(CodecError::Malformed {
            codec: Codec::Annotation,
            id: id.to_owned(),
            said: "it is written as no object".to_owned(),
        });
    };
    replaced.extend(updates.clone());
    replaced.insert("id".to_owned(), Value::from(id));
    if replaced
        .get("body")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        replaced.remove("body");
    }
    let left: Annotation =
        read_as(Value::Object(replaced)).map_err(|said| CodecError::Malformed {
            codec: Codec::Annotation,
            id: id.to_owned(),
            said,
        })?;
    let updated = intended_graph_annotation(&left)?;
    let (was_on, now_on) = (
        target_source(&current.target),
        target_source(&updated.target),
    );
    if was_on != now_on {
        return Err(CodecError::Moved {
            annotation_id: current.id.clone(),
            from: was_on.clone(),
            to: now_on.clone(),
        });
    }
    Ok(updated)
}

// ── A resource ─────────────────────────────────────────────────────────

/// A resource's properties, each by the codec's name: its `id`, `name`,
/// `entityTypes`, `format` (its display's media type),
/// `archived`, `created` (when the record says it was created), `creator`
/// (who the record says it is by, `wasAttributedTo`, each without a name, as
/// JSON), `contentChecksum`, `storageUri` where its display is stored, and
/// `madeAs` where it was made for a conversation. A resource that states no entity types has none, and one that states no
/// archived flag is not archived. Who made it and what it was made with are
/// not among them.
///
/// Refused by the field's name for a resource with no name, date,
/// attribution, display, media type or checksum: such a resource is
/// refused on the way in, and not stored and found unreadable on the way
/// out.
pub fn encode_resource(resource: &ResourceDescriptor) -> Result<Map<String, Value>, CodecError> {
    let id = resource.id.as_str();
    let refused = |field: &'static str| CodecError::Missing {
        codec: Codec::Resource,
        id: Some(id.to_owned()),
        field,
    };
    let representation =
        primary_representation(resource).ok_or_else(|| refused("representations"))?;
    if resource.name.is_empty() {
        return Err(refused("name"));
    }
    if representation.media_type.is_empty() {
        return Err(refused("representations.mediaType"));
    }
    let created = resource
        .date_created
        .as_deref()
        .filter(|at| !at.is_empty())
        .ok_or_else(|| refused("dateCreated"))?;
    let attributed = resource
        .was_attributed_to
        .as_ref()
        .ok_or_else(|| refused("wasAttributedTo"))?;
    let by = match attributed {
        OneOrMoreAgents::Agent(agent) => OneOrMoreAgents::Agent(who(agent)),
        OneOrMoreAgents::List(agents) => OneOrMoreAgents::List(agents.iter().map(who).collect()),
    };
    let checksum = representation
        .checksum
        .as_deref()
        .filter(|checksum| !checksum.is_empty())
        .ok_or_else(|| refused("representations.checksum"))?;
    let mut properties = Map::new();
    properties.insert("id".to_owned(), Value::from(id));
    properties.insert("name".to_owned(), Value::from(resource.name.as_str()));
    properties.insert(
        "entityTypes".to_owned(),
        Value::from(resource_entity_types(resource).to_vec()),
    );
    properties.insert(
        "format".to_owned(),
        Value::from(representation.media_type.as_str()),
    );
    properties.insert(
        "archived".to_owned(),
        Value::Bool(resource.archived == Some(true)),
    );
    properties.insert("created".to_owned(), Value::from(created));
    properties.insert(
        "creator".to_owned(),
        Value::from(written(&by, Codec::Resource, id)?.to_string()),
    );
    properties.insert("contentChecksum".to_owned(), Value::from(checksum));
    if let Some(location) = representation
        .storage_uri
        .as_deref()
        .filter(|location| !location.is_empty())
    {
        // The location lives on the representation, its one home.
        properties.insert("storageUri".to_owned(), Value::from(location));
    }
    if let Some(made_as) = resource.made_as {
        properties.insert("madeAs".to_owned(), Value::from(made_as.as_str()));
    }
    Ok(properties)
}

/// The resource a node is: its properties, by the codec's names, as a store
/// hands them back, trusted in nothing. Its one representation is rebuilt
/// from them. `false` and the empty list are values a node holds, not
/// absence.
///
/// Refused by the property's name for a node that lacks one a resource
/// needs, or holds one that is text as something else, and as malformed for
/// one whose properties are no resource the protocol states.
pub fn decode_resource(properties: &Map<String, Value>) -> Result<ResourceDescriptor, CodecError> {
    let Some(id) = properties
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return Err(CodecError::Missing {
            codec: Codec::Resource,
            id: None,
            field: "id",
        });
    };
    let required = |field: &'static str| match properties.get(field) {
        None | Some(Value::Null) => Err(CodecError::Missing {
            codec: Codec::Resource,
            id: Some(id.to_owned()),
            field,
        }),
        Some(Value::String(text)) if text.is_empty() => Err(CodecError::Missing {
            codec: Codec::Resource,
            id: Some(id.to_owned()),
            field,
        }),
        Some(value) => Ok(value),
    };
    let text = |field: &'static str| match required(field)? {
        Value::String(text) => Ok(text.as_str()),
        _ => Err(CodecError::NotText {
            id: id.to_owned(),
            field,
        }),
    };
    let mut representation = Map::new();
    representation.insert("mediaType".to_owned(), Value::from(text("format")?));
    representation.insert("checksum".to_owned(), Value::from(text("contentChecksum")?));
    representation.insert(
        "rel".to_owned(),
        Value::from(RepresentationRel::Display.as_str()),
    );
    if let Some(location) = properties
        .get("storageUri")
        .filter(|location| !says_nothing(location))
    {
        representation.insert("storageUri".to_owned(), location.clone());
    }
    let attributed = parsed(text("creator")?, Codec::Resource, id)?;
    let name = text("name")?;
    let entity_types = required("entityTypes")?;
    let archived = required("archived")?;
    let created = text("created")?;
    let mut described = json!({
        "@context": "https://schema.org/",
        "@id": id,
        "name": name,
        "entityTypes": entity_types,
        "representations": [representation],
        "archived": archived,
        "dateCreated": created,
        "wasAttributedTo": attributed,
    });
    if let Some(made_as) = properties.get("madeAs") {
        described["madeAs"] = made_as.clone();
    }
    read_as(described).map_err(|said| CodecError::Malformed {
        codec: Codec::Resource,
        id: id.to_owned(),
        said,
    })
}

// ── A conversation and its turns ───────────────────────────────────────

/// A conversation's properties, each by the codec's name: its `id`, and
/// `created`, when its first turn was added.
pub fn encode_conversation(
    conversation_id: &ConversationId,
    began: &str,
) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("id".to_owned(), conversation_id.to_string()),
        ("created".to_owned(), began.to_owned()),
    ])
}

/// The id of a turn's node: its conversation's id and its own, since a
/// turn's own is its conversation's alone.
pub fn turn_node_id(conversation_id: &ConversationId, turn_id: &TurnId) -> String {
    format!("{conversation_id}/{turn_id}")
}

/// A turn's properties, each by the codec's name. What it comes after and
/// what its message is are edges, which a store writes.
pub fn encode_turn(conversation_id: &ConversationId, turn_id: &TurnId) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("id".to_owned(), turn_node_id(conversation_id, turn_id)),
        ("conversationId".to_owned(), conversation_id.to_string()),
        ("turnId".to_owned(), turn_id.to_string()),
    ])
}

/// Which conversation the properties of a node are, and when it began.
pub fn decode_conversation(
    properties: &BTreeMap<String, String>,
) -> Result<(ConversationId, String), CodecError> {
    let id = properties.get("id");
    let required = |field: &'static str| {
        properties.get(field).ok_or_else(|| CodecError::Missing {
            codec: Codec::Conversation,
            id: id.cloned(),
            field,
        })
    };
    let id = required("id")?;
    Ok((id_in(id, id)?, required("created")?.clone()))
}

/// A turn, as a store finds it: by its own id, with the turns it comes after
/// and the resources that are its message, each by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldTurn {
    pub turn_id: String,
    pub after: Vec<String>,
    pub messages: Vec<String>,
}

/// The conversation the properties of its node, its turns and the ids of the
/// texts a model was given in it are. A turn comes after one other or none,
/// and has one message: a conversation with a turn of another shape is
/// refused.
pub fn decode_held_conversation(
    properties: &BTreeMap<String, String>,
    turns: Vec<HeldTurn>,
    given: &[String],
) -> Result<GraphConversation, CodecError> {
    let (conversation_id, created) = decode_conversation(properties)?;
    let turns = turns.into_iter().map(|turn| {
        let HeldTurn {
            turn_id,
            after,
            messages,
        } = turn;
        let ([] | [_], [message]) = (after.as_slice(), messages.as_slice()) else {
            return Err(CodecError::Malformed {
                codec: Codec::Conversation,
                id: conversation_id.to_string(),
                said: format!(
                    "its turn {turn_id} comes after {} turns and has {} messages",
                    after.len(),
                    messages.len()
                ),
            });
        };
        let held = GraphTurn {
            prior_turn_id: after
                .first()
                .map(|prior| id_in(&conversation_id, prior))
                .transpose()?,
            resource_id: id_in(&conversation_id, message)?,
        };
        Ok((id_in(&conversation_id, &turn_id)?, held))
    });
    Ok(GraphConversation {
        turns: turns.collect::<Result<_, _>>()?,
        given: given
            .iter()
            .map(|text| id_in(&conversation_id, text))
            .collect::<Result<_, _>>()?,
        created,
    })
}

/// The id `text` is, which what the graph holds of a conversation names.
fn id_in<T: FromStr>(conversation_id: &str, text: &str) -> Result<T, CodecError>
where
    T::Err: fmt::Display,
{
    text.parse()
        .map_err(|refused: T::Err| CodecError::Malformed {
            codec: Codec::Conversation,
            id: conversation_id.to_owned(),
            said: refused.to_string(),
        })
}
