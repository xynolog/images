//! The graph, as a service asks it: the reader and the store every driver
//! is, what their members take and answer, and the errors.
//!
//! A store is given what the record says and reads no clock of its own. A
//! resource's date, a turn's and an annotation's `created` and `modified` are
//! the ones it is handed: a store that stamped its own would date everything again on
//! every rebuild.
//!
//! The members are the ones a service calls, and no others. They assume
//! nothing every graph server lacks: no transaction spans two requests, no
//! index or constraint is managed here (a driver makes what its server needs
//! of its own), and every id is a string.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;

use serde_json::{Map, Value};
use xynolog::types::{
    Annotation, AnnotationId, ConversationId, Motivation, ResourceDescriptor, ResourceId, TurnId,
};

use crate::codec::CodecError;

/// What may change of a resource the graph holds: whether it is archived,
/// its entity types, or both, in one write. A resource is otherwise as it
/// was made, and what a change does not state stays as it was. A change
/// that states neither is no change, and this type has no way to state
/// one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceChange {
    /// Whether it is archived.
    Archived(bool),
    /// Its entity types, all of them, in place of the ones it had.
    EntityTypes(Vec<String>),
    /// Both, in one write.
    ArchivedAndEntityTypes {
        /// Whether it is archived.
        archived: bool,
        /// Its entity types, all of them, in place of the ones it had.
        entity_types: Vec<String>,
    },
}

impl ResourceChange {
    /// Whether the change leaves the resource archived; `None` where it
    /// leaves that as it was.
    pub fn archived(&self) -> Option<bool> {
        match self {
            Self::Archived(archived) | Self::ArchivedAndEntityTypes { archived, .. } => {
                Some(*archived)
            }
            Self::EntityTypes(_) => None,
        }
    }

    /// The entity types the change gives the resource; `None` where it
    /// leaves them as they were.
    pub fn entity_types(&self) -> Option<&[String]> {
        match self {
            Self::EntityTypes(entity_types) | Self::ArchivedAndEntityTypes { entity_types, .. } => {
                Some(entity_types)
            }
            Self::Archived(_) => None,
        }
    }
}

/// Which resources a listing answers, and which page of them.
///
/// `entity_types` keeps a resource that has any of them; none filters
/// nothing. `search` keeps one in which every word of it appears: in its
/// name, its storage location or one of its entity types; a search of only
/// white space is no search. `archived` keeps the archived, or the rest.
///
/// A listing is in one order, so that paging neither repeats nor drops a
/// resource: newest first, and by id where two were created at one moment.
/// A search puts ahead of that how directly a resource answers it: one named
/// exactly that, then one whose name begins with it, then one whose name has
/// every word, then one whose location or entity types had to supply a
/// word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceQuery {
    pub entity_types: Vec<String>,
    pub search: Option<String>,
    pub archived: Option<bool>,
    pub offset: usize,
    pub limit: usize,
}

/// A page of resources, and how many the query matched in all.
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceListing {
    pub resources: Vec<ResourceDescriptor>,
    pub total: usize,
}

/// A resource another links to: the annotations on the one that link to it,
/// and whether it links back.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphConnection {
    pub target_resource: ResourceDescriptor,
    pub annotations: Vec<Annotation>,
    pub bidirectional: bool,
}

/// What refers to a resource.
#[derive(Debug, Clone, PartialEq)]
pub enum Reference {
    /// An annotation that links to it.
    Annotation(Box<Annotation>),
    /// A conversation it is a message of, or a text a model was given in.
    Conversation(ConversationId),
}

/// A turn, as a store is handed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedTurn {
    pub conversation_id: ConversationId,
    pub turn_id: TurnId,
    pub turn: GraphTurn,
    /// When it was added. The conversation it begins has this for its date.
    pub created: String,
}

/// What the graph holds of a turn: the turn of its conversation it comes
/// after, or none where it begins one, and the resource that is its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphTurn {
    pub prior_turn_id: Option<TurnId>,
    pub resource_id: ResourceId,
}

/// What the graph holds of a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphConversation {
    /// When its first turn was added.
    pub created: String,
    pub turns: BTreeMap<TurnId, GraphTurn>,
    /// Each text a model was given in it, once.
    pub given: BTreeSet<ResourceId>,
}

/// How many resources have an entity type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityTypeCount {
    pub entity_type: String,
    pub count: u64,
}

/// What went wrong asking the graph.
#[derive(Debug)]
pub enum GraphError {
    /// The graph holds no resource of this id, and the write needs one: a
    /// change to it, or an annotation on it.
    ResourceAbsent(ResourceId),
    /// The graph holds no annotation of this id, and an update of it needs
    /// one.
    AnnotationAbsent(AnnotationId),
    /// The graph holds no conversation of this id, and texts are given in
    /// one.
    ConversationAbsent(ConversationId),
    /// The conversation holds no turn of this id, and another is to come
    /// after it.
    TurnAbsent {
        conversation_id: ConversationId,
        turn_id: TurnId,
    },
    /// The codec refused what the store was handed, or what it read back.
    Codec(CodecError),
    /// A resource the graph holds was created at what is no time, so a
    /// listing cannot place it.
    ResourceUndated {
        resource_id: ResourceId,
        created: String,
    },
    /// An annotation the graph holds was made at what is no time, so it has
    /// no place among others.
    AnnotationUndated {
        annotation_id: AnnotationId,
        created: String,
    },
    /// A conversation the graph holds began at what is no time, so it has no
    /// place among what refers to a resource.
    ConversationUndated {
        conversation_id: ConversationId,
        created: String,
    },
    /// The database answered with what the store could not take.
    Answered(String),
    /// The database could not be reached, or broke off.
    Unreached(String),
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GraphError::ResourceAbsent(resource_id) => {
                write!(f, "the graph holds no resource {resource_id}")
            }
            GraphError::AnnotationAbsent(annotation_id) => {
                write!(f, "the graph holds no annotation {annotation_id}")
            }
            GraphError::ConversationAbsent(conversation_id) => {
                write!(f, "the graph holds no conversation {conversation_id}")
            }
            GraphError::TurnAbsent {
                conversation_id,
                turn_id,
            } => write!(
                f,
                "the graph holds no turn {turn_id} of conversation {conversation_id}"
            ),
            GraphError::Codec(refused) => refused.fmt(f),
            GraphError::ResourceUndated {
                resource_id,
                created,
            } => write!(
                f,
                "resource {resource_id} was created at {created:?}, which is no time"
            ),
            GraphError::AnnotationUndated {
                annotation_id,
                created,
            } => write!(
                f,
                "annotation {annotation_id} was made at {created:?}, which is no time"
            ),
            GraphError::ConversationUndated {
                conversation_id,
                created,
            } => write!(
                f,
                "conversation {conversation_id} began at {created:?}, which is no time"
            ),
            GraphError::Answered(said) | GraphError::Unreached(said) => f.write_str(said),
        }
    }
}

impl std::error::Error for GraphError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            GraphError::Codec(refused) => Some(refused),
            _ => None,
        }
    }
}

impl From<CodecError> for GraphError {
    fn from(refused: CodecError) -> Self {
        GraphError::Codec(refused)
    }
}

/// The graph, as a service that only reads it asks it. A reader writes
/// nothing to its database, and makes nothing in it.
pub trait GraphReader: Send + Sync {
    /// Reach the database. A reader makes nothing there; a store makes
    /// ready what it needs of the database, which is its driver's to say.
    fn connect(&self) -> impl Future<Output = Result<(), GraphError>> + Send;

    /// Let go of whatever `connect` took. One never connected has nothing
    /// to let go of.
    fn disconnect(&self) -> impl Future<Output = Result<(), GraphError>> + Send;

    /// The resource of this id; `None` for one the graph does not hold, and
    /// for a stub.
    fn get_resource(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<Option<ResourceDescriptor>, GraphError>> + Send;

    /// The page of resources a query answers, and how many it matched.
    fn list_resources(
        &self,
        query: &ResourceQuery,
    ) -> impl Future<Output = Result<ResourceListing, GraphError>> + Send;

    /// The annotations on a resource, newest first, and by id where two
    /// were made at one moment.
    fn get_resource_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<Vec<Annotation>, GraphError>> + Send;

    /// What refers to a resource: the annotations, on any resource, that
    /// link to it, and each conversation it is a message of or was given in,
    /// once. Newest first, and by id where two were made at one moment,
    /// whichever each is. Of one motivation, the annotations alone: a
    /// conversation has none.
    fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        motivation: Option<Motivation>,
    ) -> impl Future<Output = Result<Vec<Reference>, GraphError>> + Send;

    /// The resources this one's references link to, one connection for each
    /// the graph holds, with the references that link to it.
    fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<Vec<GraphConnection>, GraphError>> + Send;

    /// How many resources have each entity type: the most first, and by
    /// name where two have as many.
    fn get_entity_type_stats(
        &self,
    ) -> impl Future<Output = Result<Vec<EntityTypeCount>, GraphError>> + Send;
}

/// The graph, as the service that writes it asks it: a reader's members and
/// the writes.
pub trait GraphDatabase: GraphReader {
    /// Store a resource, and answer it as the graph holds it. Stored again,
    /// it is replaced: the write is the same twice. A stub of it is filled
    /// in.
    fn create_resource(
        &self,
        resource: &ResourceDescriptor,
    ) -> impl Future<Output = Result<ResourceDescriptor, GraphError>> + Send;

    /// Change what may change of a resource, and answer it as the graph
    /// then holds it. Refused for one the graph does not hold.
    fn update_resource(
        &self,
        resource_id: &ResourceId,
        change: &ResourceChange,
    ) -> impl Future<Output = Result<ResourceDescriptor, GraphError>> + Send;

    /// Remove a resource and the annotations on it. Another resource's
    /// annotation that links here is that resource's, and stays, and so does
    /// its link, one being written as this is done among them: a resource
    /// deleted and stored again is followed by the same links. A conversation
    /// stays as it was, the turn whose message this is and the text this is
    /// among it.
    fn delete_resource(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<(), GraphError>> + Send;

    /// Store an annotation under its own id, and answer it as the graph
    /// holds it. Refused for an annotation the codec refuses, and for one on
    /// a resource the graph does not hold.
    fn create_annotation(
        &self,
        annotation: &Annotation,
    ) -> impl Future<Output = Result<Annotation, GraphError>> + Send;

    /// The annotation of this id; `None` for one the graph does not hold.
    fn get_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> impl Future<Output = Result<Option<Annotation>, GraphError>> + Send;

    /// Replace the fields `updates` names, by the names the wire gives them,
    /// and answer what the update leaves: `codec::updated_annotation`'s to
    /// say, written whole, its row, its tag edges and its link. Refused for
    /// an annotation the graph does not hold, and for an update that names
    /// another resource.
    fn update_annotation(
        &self,
        annotation_id: &AnnotationId,
        updates: &Map<String, Value>,
    ) -> impl Future<Output = Result<Annotation, GraphError>> + Send;

    /// Remove an annotation. One the graph does not hold is no failure.
    fn delete_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> impl Future<Output = Result<(), GraphError>> + Send;

    /// Store a turn, with the conversation it is in where it is the first the
    /// graph holds of it. Stored again, it is replaced: what it comes after
    /// and what its message is are what is said now, and no other turn and no
    /// date changes. A message the graph does not hold is made a stub.
    /// Refused, and nothing written, where the turn it comes after is not in
    /// the conversation.
    fn store_turn(&self, turn: &AddedTurn) -> impl Future<Output = Result<(), GraphError>> + Send;

    /// Have a conversation refer to each text a model was given in it. One it
    /// refers to already is no second reference, and one the graph does not
    /// hold is made a stub. Refused for a conversation the graph does not
    /// hold.
    fn give_texts(
        &self,
        conversation_id: &ConversationId,
        given: &[ResourceId],
    ) -> impl Future<Output = Result<(), GraphError>> + Send;

    /// The conversation of this id; `None` for one the graph does not hold.
    fn get_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> impl Future<Output = Result<Option<GraphConversation>, GraphError>> + Send;

    /// Remove a conversation and its turns. Its messages and the texts given
    /// in it are resources, and stay. One the graph does not hold is no
    /// failure.
    fn delete_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> impl Future<Output = Result<(), GraphError>> + Send;

    /// Remove everything the graph holds.
    fn clear_database(&self) -> impl Future<Output = Result<(), GraphError>> + Send;
}
