//! The graph in a JanusGraph: the store the service that writes the graph
//! is handed, and the reader a service that only reads it is handed. Each
//! sends `statements`' scripts over JanusGraph's connection, and reads what
//! comes back by `answers`.
//!
//! What it stores:
//!
//! - a resource is a vertex `Resource` whose properties are the codec's
//!   row, its entity types as their JSON text, which is how a Gremlin store
//!   keeps a list;
//! - an annotation is a vertex `Annotation` whose properties are exactly
//!   the codec's row; an edge `BELONGS_TO` to the resource it is on; an
//!   edge `REFERENCES` to the resource it links to; and an edge `TAGGED_AS`
//!   to an `EntityType` vertex, by its `name`, for each entity tag.
//!
//! It does what the Python store it was ported from does, and that is not
//! everywhere what a store does:
//!
//! - a resource stored again is a second vertex, and so is an annotation;
//! - deleting a resource leaves the annotations on it;
//! - the resource an annotation is on, and the one it links to, are not
//!   looked for before the annotation is written;
//! - no entity tag is read back, so an update takes an annotation's tags
//!   away unless it states them;
//! - annotations are answered in the order the server gives them, and
//!   those that link to a resource whatever motivation is asked for; a
//!   connection holds every annotation that is not a highlight and is never
//!   bidirectional; and entity types are counted in no order.
//!
//! The store reads no clock.

use serde_json::{Map, Value};
use xynolog::annotations::{body_source, entity_types, target_source};
use xynolog::resources::resource_entity_types;
use xynolog::types::{
    Annotation, AnnotationId, JanusGraphConfig, Motivation, ResourceDescriptor, ResourceId,
};
use xynolog_graph::codec::{
    decode_resource, encode_annotation, encode_resource, intended_graph_annotation,
    updated_annotation,
};
use xynolog_graph::listing::query_resources;
use xynolog_graph::store::{
    EntityTypeCount, GraphConnection, GraphDatabase, GraphError, GraphReader, ResourceChange,
    ResourceListing, ResourceQuery,
};

use super::answers::{annotation, count, names, resource};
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

    async fn resources(&self) -> Result<Vec<ResourceDescriptor>, GraphError> {
        let vertices = self.run(statements::resources()).await?;
        vertices.iter().map(resource).collect()
    }

    async fn list_resources(&self, query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
        query_resources(self.resources().await?, query)
    }

    async fn tags(&self, annotation_id: &AnnotationId) -> Result<Vec<String>, GraphError> {
        names(&self.run(statements::tags(annotation_id)).await?)
    }

    /// The annotation each vertex is, with its tags: one request more for
    /// each.
    async fn with_tags(&self, vertices: Vec<Value>) -> Result<Vec<Annotation>, GraphError> {
        let mut annotations = Vec::with_capacity(vertices.len());
        for vertex in &vertices {
            let id = annotation(vertex, &[])?.id;
            annotations.push(annotation(vertex, &self.tags(&id).await?)?);
        }
        Ok(annotations)
    }

    async fn get_resource_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<Annotation>, GraphError> {
        let vertices = self
            .run(statements::annotations_by("resourceId", resource_id))
            .await?;
        self.with_tags(vertices).await
    }

    async fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        _motivation: Option<Motivation>,
    ) -> Result<Vec<Annotation>, GraphError> {
        let vertices = self
            .run(statements::annotations_by("source", resource_id))
            .await?;
        self.with_tags(vertices).await
    }

    async fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<GraphConnection>, GraphError> {
        let mut connections: Vec<GraphConnection> = Vec::new();
        for reference in self.get_resource_annotations(resource_id).await? {
            if reference.motivation == Motivation::Highlighting {
                continue;
            }
            let Some(linked) = body_source(reference.body.as_ref()) else {
                continue;
            };
            let Some(target) = self.get_resource(linked).await? else {
                continue;
            };
            match connections
                .iter_mut()
                .find(|connection| connection.target_resource.id == target.id)
            {
                Some(connection) => connection.annotations.push(reference),
                None => connections.push(GraphConnection {
                    target_resource: target,
                    annotations: vec![reference],
                    bidirectional: false,
                }),
            }
        }
        Ok(connections)
    }

    async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
        let mut counted: Vec<EntityTypeCount> = Vec::new();
        for resource in self.resources().await? {
            for entity_type in resource_entity_types(&resource) {
                match counted
                    .iter_mut()
                    .find(|counted| &counted.entity_type == entity_type)
                {
                    Some(counted) => counted.count += 1,
                    None => counted.push(EntityTypeCount {
                        entity_type: entity_type.clone(),
                        count: 1,
                    }),
                }
            }
        }
        Ok(counted)
    }

    async fn get_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, GraphError> {
        let vertices = self.run(statements::annotation(annotation_id)).await?;
        match vertices.first() {
            Some(vertex) => Ok(Some(annotation(vertex, &self.tags(annotation_id).await?)?)),
            None => Ok(None),
        }
    }
}

/// A graph in a JanusGraph, as a service that only reads it asks it: made
/// of what the store is made of, and asking the store's own reads. It
/// makes nothing in the graph.
pub struct JanusGraphReader(Reads);

impl JanusGraphReader {
    /// A reader of the JanusGraph `config` names. Nothing is asked of it
    /// until it connects.
    pub fn new(config: &JanusGraphConfig) -> Result<Self, GraphError> {
        Reads::new(config).map(JanusGraphReader)
    }
}

/// A graph in a JanusGraph, as the service that writes it asks it. See the
/// module's documentation.
pub struct JanusGraphDatabase(Reads);

impl JanusGraphDatabase {
    /// A store in the JanusGraph `config` names. Nothing is asked of it
    /// until it connects.
    pub fn new(config: &JanusGraphConfig) -> Result<Self, GraphError> {
        Reads::new(config).map(JanusGraphDatabase)
    }

    /// An edge from an annotation to the entity type of a name, whose
    /// vertex is made where the graph has none.
    async fn tag(&self, annotation_id: &AnnotationId, name: &str) -> Result<(), GraphError> {
        let held = self.0.run(statements::entity_types_named(name)).await?;
        if held.first().map(count).transpose()? == Some(0) {
            self.0.run(statements::entity_type_added(name)).await?;
        }
        self.0
            .run(statements::tag_added(annotation_id, name))
            .await
            .map(drop)
    }

    /// An edge from an annotation to the resource it links to.
    async fn link(
        &self,
        annotation_id: &AnnotationId,
        linked: &ResourceId,
    ) -> Result<(), GraphError> {
        self.0
            .run(statements::edge_added(annotation_id, "REFERENCES", linked))
            .await
            .map(drop)
    }
}

/// The reads, as the reader's and the store's own.
macro_rules! reads {
    ($graph:ty) => {
        impl GraphReader for $graph {
            async fn connect(&self) -> Result<(), GraphError> {
                self.0.reached().await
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
            ) -> Result<Vec<Annotation>, GraphError> {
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

impl GraphDatabase for JanusGraphDatabase {
    async fn create_resource(
        &self,
        resource: &ResourceDescriptor,
    ) -> Result<ResourceDescriptor, GraphError> {
        let properties = encode_resource(resource)?;
        self.0.run(statements::resource_added(&properties)).await?;
        Ok(decode_resource(&properties)?)
    }

    async fn update_resource(
        &self,
        resource_id: &ResourceId,
        change: &ResourceChange,
    ) -> Result<ResourceDescriptor, GraphError> {
        self.0
            .run(statements::resource_changed(resource_id, change))
            .await?;
        self.0
            .get_resource(resource_id)
            .await?
            .ok_or_else(|| GraphError::ResourceAbsent(resource_id.clone()))
    }

    async fn delete_resource(&self, resource_id: &ResourceId) -> Result<(), GraphError> {
        self.0
            .run(statements::resource_dropped(resource_id))
            .await
            .map(drop)
    }

    async fn create_annotation(&self, annotation: &Annotation) -> Result<Annotation, GraphError> {
        let stored = intended_graph_annotation(annotation)?;
        let properties = encode_annotation(&stored)?;
        self.0
            .run(statements::annotation_added(&properties))
            .await?;
        self.0
            .run(statements::edge_added(
                &stored.id,
                "BELONGS_TO",
                target_source(&stored.target),
            ))
            .await?;
        if let Some(linked) = body_source(stored.body.as_ref()) {
            self.link(&stored.id, linked).await?;
        }
        for tag in entity_types(&stored) {
            self.tag(&stored.id, tag).await?;
        }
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
        let Some(current) = self.0.get_annotation(annotation_id).await? else {
            return Err(GraphError::AnnotationAbsent(annotation_id.clone()));
        };
        let updated = updated_annotation(&current, updates)?;
        self.0
            .run(statements::annotation_rewritten(
                annotation_id,
                &encode_annotation(&updated)?,
            ))
            .await?;
        self.0
            .run(statements::edges_dropped(annotation_id, "TAGGED_AS"))
            .await?;
        for tag in entity_types(&updated) {
            self.tag(annotation_id, tag).await?;
        }
        self.0
            .run(statements::edges_dropped(annotation_id, "REFERENCES"))
            .await?;
        if let Some(linked) = body_source(updated.body.as_ref()) {
            self.link(annotation_id, linked).await?;
        }
        Ok(updated)
    }

    async fn delete_annotation(&self, annotation_id: &AnnotationId) -> Result<(), GraphError> {
        self.0
            .run(statements::annotation_dropped(annotation_id))
            .await
            .map(drop)
    }

    async fn clear_database(&self) -> Result<(), GraphError> {
        self.0.run(statements::cleared()).await.map(drop)
    }
}
