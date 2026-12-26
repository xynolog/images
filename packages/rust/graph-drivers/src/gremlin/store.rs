//! The graph in a JanusGraph: the store the service that writes the graph
//! is handed, and the reader a service that only reads it is handed. Each
//! sends `statements`' scripts over JanusGraph's connection, and reads what
//! comes back by `answers`.
//!
//! What it stores, in the shape Protocol's graph schema table states:
//!
//! - a resource is a vertex `Resource` whose properties are exactly the
//!   codec's row, its entity types as their JSON text, which is how a
//!   Gremlin store keeps a list;
//! - an annotation is a vertex `Annotation` whose properties are exactly
//!   the codec's row; an edge `BELONGS_TO` to the resource it is on; an
//!   edge `REFERENCES` to the resource it links to; and an edge `TAGGED_AS`
//!   to an `EntityType` vertex, by its `name`, for each entity tag;
//! - a conversation is a vertex `Conversation` and a turn a vertex `Turn`,
//!   their properties the codec's rows; a turn has an edge `PART_OF` to its
//!   conversation, one `COMES_AFTER` to the turn it comes after and one
//!   `HAS_MESSAGE` to its message; and a conversation has an edge `WAS_GIVEN`
//!   to each text a model was given in it;
//! - a resource that a link, a turn or a conversation goes to and the graph
//!   has not been given yet is a stub, and so is one that was deleted: a `Resource` of its id and `stub: true`,
//!   and nothing else. No read answers it, lists it, counts it or follows
//!   it. Storing the resource fills it in, and the mark goes.
//!
//! The codec's `id` is kept as `identifier` (`super::spelled`). Each vertex
//! is found by its kind's key, never by the id the server gives it. The live
//! leg (`examples/janusgraph_live.rs`) holds those names to the table, by
//! what the graph holds once the store has written to it.
//!
//! The indexes are the store's to make, when it connects (`indexes`): a
//! unique one, with a lock, on each kind of node's key, which keeps two
//! writers at once from making two vertices of one key, and one on each
//! lookup annotations and turns are found by. A reader makes none of them: connecting
//! a reader asks the server for an answer, which changes nothing there.
//!
//! A listing, the order annotations and conversations are answered in and the
//! count of entity types are `xynolog_graph::listing`'s, from every resource the graph holds
//! and every annotation a read finds, as the memory store answers them.
//!
//! Every write is one request, which the server runs in one transaction,
//! but an annotation's update: a read, and then the write the codec
//! computes from it, which rewrites the annotation only if the graph still
//! holds it. Nothing keeps another writer from changing the annotation
//! between the two: the service that writes the graph is its one writer.
//!
//! The store reads no clock.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use xynolog::annotations::{body_source, entity_types, target_source};
use xynolog::types::{
    Annotation, AnnotationId, ConversationId, JanusGraphConfig, Motivation, ResourceDescriptor,
    ResourceId,
};
use xynolog_graph::codec::{
    encode_annotation, encode_resource, intended_graph_annotation, updated_annotation,
};
use xynolog_graph::listing::{
    entity_type_counts, newest_first, query_resources, references_newest_first,
};
use xynolog_graph::store::{
    AddedTurn, EntityTypeCount, GraphConnection, GraphConversation, GraphDatabase, GraphError,
    GraphReader, Reference, ResourceChange, ResourceListing, ResourceQuery,
};

use super::answers::{
    annotations, conversation, conversations_began, count, field, held_indexes, one, resource,
};
use super::indexes::{kept, lacking};
use super::statements::{self, Statement};
use crate::janusgraph::Connection;

/// What the reader and the store share: the way to the server, and the
/// reads asked over it.
struct Reads {
    connection: Connection,
}

impl Reads {
    fn new(config: &JanusGraphConfig) -> Result<Reads, GraphError> {
        Ok(Reads {
            connection: Connection::new(config)?,
        })
    }

    async fn run(&self, statement: Statement) -> Result<Vec<Value>, GraphError> {
        self.connection.run(&statement).await
    }

    /// An answer of the server, which changes nothing there.
    async fn reached(&self) -> Result<(), GraphError> {
        self.run(statements::reached()).await.map(drop)
    }

    async fn get_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceDescriptor>, GraphError> {
        let vertices = self.run(statements::resource(resource_id)).await?;
        vertices.first().map(resource).transpose()
    }

    /// Every resource the graph holds, but a stub.
    async fn resources(&self) -> Result<Vec<ResourceDescriptor>, GraphError> {
        let vertices = self.run(statements::resources()).await?;
        vertices.iter().map(resource).collect()
    }

    async fn list_resources(&self, query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
        query_resources(self.resources().await?, query)
    }

    async fn get_resource_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<Annotation>, GraphError> {
        let answered = self.run(statements::annotations_on(resource_id)).await?;
        newest_first(annotations(&answered)?)
    }

    async fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        motivation: Option<Motivation>,
    ) -> Result<Vec<Reference>, GraphError> {
        let answered = self
            .run(statements::annotations_linking(resource_id, motivation))
            .await?;
        let linking = annotations(&answered)?;
        // A conversation has no motivation, and is not asked for by one.
        let referring = match motivation {
            None => {
                self.run(statements::conversations_referring(resource_id))
                    .await?
            }
            Some(_) => Vec::new(),
        };
        references_newest_first(linking, conversations_began(&referring)?)
    }

    async fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<GraphConnection>, GraphError> {
        let answered = self.run(statements::references(resource_id)).await?;
        let mut connections: BTreeMap<ResourceId, GraphConnection> = BTreeMap::new();
        for reference in &answered {
            let [link] = annotations(std::slice::from_ref(reference))?
                .try_into()
                .map_err(|_| {
                    GraphError::Answered("a reference was answered as no annotation".to_owned())
                })?;
            let target = resource(field(reference, "d")?)?;
            let back = count(field(reference, "back")?)? > 0;
            connections
                .entry(target.id.clone())
                .or_insert_with(|| GraphConnection {
                    target_resource: target,
                    annotations: Vec::new(),
                    bidirectional: back,
                })
                .annotations
                .push(link);
        }
        connections
            .into_values()
            .map(|connection| {
                Ok(GraphConnection {
                    annotations: newest_first(connection.annotations)?,
                    ..connection
                })
            })
            .collect()
    }

    async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
        Ok(entity_type_counts(&self.resources().await?))
    }

    async fn get_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, GraphError> {
        let answered = self.run(statements::annotation(annotation_id)).await?;
        Ok(annotations(&answered)?.into_iter().next())
    }
}

/// A graph in a JanusGraph, as a service that only reads it asks it: made
/// of what the store is made of, and asking the store's own reads. It
/// makes nothing in the graph: connecting asks the server for an answer,
/// and a read of a graph nothing has written to answers nothing.
pub struct JanusGraphReader(Reads);

impl JanusGraphReader {
    /// A reader of the JanusGraph `config` names. Nothing is asked of it
    /// until it connects. A host that is no host is refused, naming its
    /// member.
    pub fn new(config: &JanusGraphConfig) -> Result<Self, GraphError> {
        Reads::new(config).map(JanusGraphReader)
    }
}

/// A graph in a JanusGraph, as the service that writes it asks it. See the
/// module's documentation.
pub struct JanusGraphDatabase(Reads);

impl JanusGraphDatabase {
    /// A store in the JanusGraph `config` names. Nothing is asked of it
    /// until it connects, which makes its indexes. A host that is no host is
    /// refused, naming its member.
    pub fn new(config: &JanusGraphConfig) -> Result<Self, GraphError> {
        Reads::new(config).map(JanusGraphDatabase)
    }
}

/// The reads, as the reader's and the store's own.
macro_rules! reads {
    ($graph:ty) => {
        impl GraphReader for $graph {
            async fn connect(&self) -> Result<(), GraphError> {
                self.ready().await
            }

            /// Nothing to let go of: the connections close when the graph is
            /// dropped.
            async fn disconnect(&self) -> Result<(), GraphError> {
                Ok(())
            }

            async fn get_resource(
                &self,
                resource_id: &ResourceId,
            ) -> Result<Option<ResourceDescriptor>, GraphError> {
                self.0.get_resource(resource_id).await
            }

            async fn list_resources(
                &self,
                query: &ResourceQuery,
            ) -> Result<ResourceListing, GraphError> {
                self.0.list_resources(query).await
            }

            async fn get_resource_annotations(
                &self,
                resource_id: &ResourceId,
            ) -> Result<Vec<Annotation>, GraphError> {
                self.0.get_resource_annotations(resource_id).await
            }

            async fn get_resource_referenced_by(
                &self,
                resource_id: &ResourceId,
                motivation: Option<Motivation>,
            ) -> Result<Vec<Reference>, GraphError> {
                self.0
                    .get_resource_referenced_by(resource_id, motivation)
                    .await
            }

            async fn get_resource_connections(
                &self,
                resource_id: &ResourceId,
            ) -> Result<Vec<GraphConnection>, GraphError> {
                self.0.get_resource_connections(resource_id).await
            }

            async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
                self.0.get_entity_type_stats().await
            }
        }
    };
}

reads!(JanusGraphReader);
reads!(JanusGraphDatabase);

impl JanusGraphReader {
    /// A reader needs nothing made, and makes nothing.
    async fn ready(&self) -> Result<(), GraphError> {
        self.0.reached().await
    }
}

impl JanusGraphDatabase {
    /// Reach the server, and hold the graph to the store's indexes: make
    /// those it lacks where it holds nothing, refuse it where it holds data
    /// without them, and refuse it where one is not as the store keeps it.
    async fn ready(&self) -> Result<(), GraphError> {
        self.0.reached().await?;
        let lacked = lacking(&held_indexes(&self.0.run(statements::indexes()).await?)?);
        if !lacked.is_empty() {
            if count(one(&self.0.run(statements::holds_anything()).await?)?)? > 0 {
                let names: Vec<&str> = lacked.iter().map(|index| index.name.as_str()).collect();
                return Err(GraphError::Answered(format!(
                    "the JanusGraph holds data without the store's indexes {}: JanusGraph indexes only what is written after an index is made, so the store makes them only in a graph that holds nothing",
                    names.join(", ")
                )));
            }
            self.0.run(statements::indexes_made(&lacked)).await?;
        }
        kept(&held_indexes(&self.0.run(statements::indexes()).await?)?)
    }

    /// What `write` states, written whole: answered refused by `absent` where
    /// the statement wrote nothing.
    async fn wrote(
        &self,
        write: Statement,
        absent: impl FnOnce() -> GraphError,
    ) -> Result<(), GraphError> {
        if count(one(&self.0.run(write).await?)?)? == 0 {
            return Err(absent());
        }
        Ok(())
    }
}

impl GraphDatabase for JanusGraphDatabase {
    async fn create_resource(
        &self,
        resource: &ResourceDescriptor,
    ) -> Result<ResourceDescriptor, GraphError> {
        let properties = encode_resource(resource)?;
        let vertices = self
            .0
            .run(statements::resource_stored(&resource.id, &properties))
            .await?;
        self::resource(one(&vertices)?)
    }

    async fn update_resource(
        &self,
        resource_id: &ResourceId,
        change: &ResourceChange,
    ) -> Result<ResourceDescriptor, GraphError> {
        let vertices = self
            .0
            .run(statements::resource_changed(resource_id, change))
            .await?;
        match vertices.first() {
            Some(vertex) => resource(vertex),
            None => Err(GraphError::ResourceAbsent(resource_id.clone())),
        }
    }

    async fn delete_resource(&self, resource_id: &ResourceId) -> Result<(), GraphError> {
        self.0
            .run(statements::resource_deleted(resource_id))
            .await
            .map(drop)
    }

    async fn create_annotation(&self, annotation: &Annotation) -> Result<Annotation, GraphError> {
        let stored = intended_graph_annotation(annotation)?;
        let properties = encode_annotation(&stored)?;
        let on = target_source(&stored.target);
        self.wrote(
            statements::annotation_stored(
                &stored.id,
                on,
                &properties,
                &entity_types(&stored),
                body_source(stored.body.as_ref()),
            ),
            || GraphError::ResourceAbsent(on.clone()),
        )
        .await?;
        Ok(stored)
    }

    async fn get_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, GraphError> {
        self.0.get_annotation(annotation_id).await
    }

    async fn update_annotation(
        &self,
        annotation_id: &AnnotationId,
        updates: &Map<String, Value>,
    ) -> Result<Annotation, GraphError> {
        let absent = || GraphError::AnnotationAbsent(annotation_id.clone());
        let Some(current) = self.0.get_annotation(annotation_id).await? else {
            return Err(absent());
        };
        let updated = updated_annotation(&current, updates)?;
        self.wrote(
            statements::annotation_rewritten(
                annotation_id,
                &encode_annotation(&updated)?,
                &entity_types(&updated),
                body_source(updated.body.as_ref()),
            ),
            absent,
        )
        .await?;
        Ok(updated)
    }

    async fn delete_annotation(&self, annotation_id: &AnnotationId) -> Result<(), GraphError> {
        self.0
            .run(statements::annotation_deleted(annotation_id))
            .await
            .map(drop)
    }

    async fn store_turn(&self, added: &AddedTurn) -> Result<(), GraphError> {
        self.wrote(statements::turn_stored(added), || {
            let conversation_id = added.conversation_id.clone();
            match added.turn.prior_turn_id.clone() {
                Some(turn_id) => GraphError::TurnAbsent {
                    conversation_id,
                    turn_id,
                },
                None => GraphError::Answered(format!(
                    "the first turn {} of conversation {conversation_id} was not written",
                    added.turn_id
                )),
            }
        })
        .await
    }

    async fn give_texts(
        &self,
        conversation_id: &ConversationId,
        given: &[ResourceId],
    ) -> Result<(), GraphError> {
        self.wrote(statements::texts_given(conversation_id, given), || {
            GraphError::ConversationAbsent(conversation_id.clone())
        })
        .await
    }

    async fn get_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> Result<Option<GraphConversation>, GraphError> {
        let answered = self
            .0
            .run(statements::conversation(conversation_id))
            .await?;
        answered.first().map(conversation).transpose()
    }

    async fn delete_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> Result<(), GraphError> {
        self.0
            .run(statements::conversation_deleted(conversation_id))
            .await
            .map(drop)
    }

    async fn clear_database(&self) -> Result<(), GraphError> {
        self.0.run(statements::cleared()).await.map(drop)
    }
}
