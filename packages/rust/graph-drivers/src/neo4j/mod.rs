//! The graph in a Neo4j: the store the service that writes the graph is
//! handed, and the reader a service that only reads it is handed.
//!
//! Each statement is carried by the connection the address's scheme picks:
//! Bolt, through `xynolog-bolt`, or the Query API, over HTTP
//! (`connection`). Connecting reaches the database. Nothing is made there
//! yet, and each read and write answers nothing.

mod address;
mod connection;
mod query_api;

use std::borrow::Cow;

use serde_json::{Map, Value};
use xynolog::types::{
    Annotation, AnnotationId, Motivation, Neo4jGraphConfig, ResourceDescriptor, ResourceId,
};
use xynolog_graph::store::{
    EntityTypeCount, GraphConnection, GraphDatabase, GraphError, GraphReader, ResourceChange,
    ResourceListing, ResourceQuery,
};

use self::connection::{Connection, Statement};

/// The way to the database.
struct Reads {
    connection: Connection,
}

impl Reads {
    fn new(config: &Neo4jGraphConfig, password: &str) -> Result<Reads, GraphError> {
        let address = address::address(&config.uri)?;
        Ok(Reads {
            connection: Connection::new(address, &config.username, password, &config.database)?,
        })
    }

    /// An answer of the database, which changes nothing there.
    async fn reached(&self) -> Result<(), GraphError> {
        self.connection
            .run(Statement {
                text: Cow::Borrowed("RETURN 1"),
                parameters: Map::new(),
            })
            .await
            .map(drop)
    }
}

/// A graph in a Neo4j, as a service that only reads it asks it.
pub struct Neo4jGraphReader(Reads);

impl Neo4jGraphReader {
    /// A reader of the Neo4j `config` names, signed in as its user with
    /// `password`. Nothing is dialled until it connects. An address that
    /// reaches no Neo4j is refused, naming it.
    pub fn new(config: &Neo4jGraphConfig, password: &str) -> Result<Self, GraphError> {
        Reads::new(config, password).map(Neo4jGraphReader)
    }
}

/// A graph in a Neo4j, as the service that writes it asks it.
pub struct Neo4jGraphDatabase(Reads);

impl Neo4jGraphDatabase {
    /// A store in the Neo4j `config` names, signed in as its user with
    /// `password`. Nothing is dialled until it connects. An address that
    /// reaches no Neo4j is refused, naming it.
    pub fn new(config: &Neo4jGraphConfig, password: &str) -> Result<Self, GraphError> {
        Reads::new(config, password).map(Neo4jGraphDatabase)
    }
}

/// The reads, as the reader's and the store's own: each answers nothing.
macro_rules! reads {
    ($graph:ty) => {
        impl GraphReader for $graph {
            async fn connect(&self) -> Result<(), GraphError> {
                self.0.reached().await
            }

            async fn disconnect(&self) -> Result<(), GraphError> {
                Ok(())
            }

            async fn get_resource(
                &self,
                _resource_id: &ResourceId,
            ) -> Result<Option<ResourceDescriptor>, GraphError> {
                Ok(None)
            }

            async fn list_resources(
                &self,
                _query: &ResourceQuery,
            ) -> Result<ResourceListing, GraphError> {
                Ok(ResourceListing {
                    resources: Vec::new(),
                    total: 0,
                })
            }

            async fn get_resource_annotations(
                &self,
                _resource_id: &ResourceId,
            ) -> Result<Vec<Annotation>, GraphError> {
                Ok(Vec::new())
            }

            async fn get_resource_referenced_by(
                &self,
                _resource_id: &ResourceId,
                _motivation: Option<Motivation>,
            ) -> Result<Vec<Annotation>, GraphError> {
                Ok(Vec::new())
            }

            async fn get_resource_connections(
                &self,
                _resource_id: &ResourceId,
            ) -> Result<Vec<GraphConnection>, GraphError> {
                Ok(Vec::new())
            }

            async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
                Ok(Vec::new())
            }
        }
    };
}

reads!(Neo4jGraphReader);
reads!(Neo4jGraphDatabase);

impl GraphDatabase for Neo4jGraphDatabase {
    async fn create_resource(
        &self,
        resource: &ResourceDescriptor,
    ) -> Result<ResourceDescriptor, GraphError> {
        Ok(resource.clone())
    }

    async fn update_resource(
        &self,
        resource_id: &ResourceId,
        _change: &ResourceChange,
    ) -> Result<ResourceDescriptor, GraphError> {
        Err(GraphError::ResourceAbsent(resource_id.clone()))
    }

    async fn delete_resource(&self, _resource_id: &ResourceId) -> Result<(), GraphError> {
        Ok(())
    }

    async fn create_annotation(&self, annotation: &Annotation) -> Result<Annotation, GraphError> {
        Ok(annotation.clone())
    }

    async fn get_annotation(
        &self,
        _annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, GraphError> {
        Ok(None)
    }

    async fn update_annotation(
        &self,
        annotation_id: &AnnotationId,
        _updates: &Map<String, Value>,
    ) -> Result<Annotation, GraphError> {
        Err(GraphError::AnnotationAbsent(annotation_id.clone()))
    }

    async fn delete_annotation(&self, _annotation_id: &AnnotationId) -> Result<(), GraphError> {
        Ok(())
    }

    async fn clear_database(&self) -> Result<(), GraphError> {
        Ok(())
    }
}
