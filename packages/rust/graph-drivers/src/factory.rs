//! The store and the reader a service's configuration names.
//!
//! A configuration states which graph, as Protocol's `GraphConfig`. A store
//! or a reader is made without dialling anything: it reaches its database
//! when it is connected. A kind of store this build was made without is
//! refused, by the name of its feature.
//!
//! A reader is a `GraphReaderDriver`, which has the reads and no write, and
//! hands out nothing that writes: a service holding one cannot write to the
//! graph, and the compiler, not trust, holds it.

use std::fmt;

use serde_json::{Map, Value};
use xynolog::types::{
    Annotation, AnnotationId, GraphConfig, Motivation, ResourceDescriptor, ResourceId,
};
use xynolog_graph::store::{
    EntityTypeCount, GraphConnection, GraphDatabase, GraphError, GraphReader, ResourceChange,
    ResourceListing, ResourceQuery,
};

use crate::memory::MemoryGraphDatabase;

/// Why no store or reader was made of a configuration.
#[derive(Debug)]
pub enum FactoryError {
    /// The configuration names a kind of store this build was made without:
    /// the feature of that name is off.
    FeatureOff(&'static str),
}

impl fmt::Display for FactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FactoryError::FeatureOff(feature) => write!(
                f,
                "the configuration names the {feature} store, and this build was made without the `{feature}` feature"
            ),
        }
    }
}

impl std::error::Error for FactoryError {}

/// The store a configuration names.
pub enum GraphStoreDriver {
    Memory(MemoryGraphDatabase),
}

/// The reader a configuration names: the reads of a graph, and no write.
pub struct GraphReaderDriver(Reader);

/// Each kind of reader, out of reach of whoever holds one: a store's
/// writes cannot be had back from it.
enum Reader {
    /// A graph of its own that nothing writes to.
    Memory(MemoryGraphDatabase),
}

/// The store of the graph `config` names, not yet connected: nothing is
/// dialled until it is.
pub fn create_graph_database(config: &GraphConfig) -> Result<GraphStoreDriver, FactoryError> {
    match config {
        GraphConfig::MemoryGraphConfig(_) => {
            Ok(GraphStoreDriver::Memory(MemoryGraphDatabase::new()))
        }
        GraphConfig::Neo4jGraphConfig(_) => Err(FactoryError::FeatureOff("neo4j")),
        GraphConfig::JanusGraphConfig(_) => Err(FactoryError::FeatureOff("janusgraph")),
    }
}

/// The reader of the graph `config` names, not yet connected: nothing is
/// dialled until it is. A reader makes nothing in its database. A reader in
/// memory is a graph of its own, held in the process, that nothing writes
/// to: it answers every read with nothing.
pub fn create_graph_reader(config: &GraphConfig) -> Result<GraphReaderDriver, FactoryError> {
    match config {
        GraphConfig::MemoryGraphConfig(_) => Ok(GraphReaderDriver(Reader::Memory(
            MemoryGraphDatabase::new(),
        ))),
        GraphConfig::Neo4jGraphConfig(_) => Err(FactoryError::FeatureOff("neo4j")),
        GraphConfig::JanusGraphConfig(_) => Err(FactoryError::FeatureOff("janusgraph")),
    }
}

/// Ask whichever store it is.
macro_rules! each_store {
    ($driver:expr, $store:ident => $asked:expr) => {
        match $driver {
            GraphStoreDriver::Memory($store) => $asked,
        }
    };
}

/// Ask whichever reader it is.
macro_rules! each_reader {
    ($driver:expr, $reader:ident => $asked:expr) => {
        match &$driver.0 {
            Reader::Memory($reader) => $asked,
        }
    };
}

/// The reads every store and every reader makes, by the one it is.
macro_rules! reads {
    ($each:ident) => {
        async fn connect(&self) -> Result<(), GraphError> {
            $each!(self, graph => graph.connect().await)
        }

        async fn disconnect(&self) -> Result<(), GraphError> {
            $each!(self, graph => graph.disconnect().await)
        }

        async fn get_resource(
            &self,
            resource_id: &ResourceId,
        ) -> Result<Option<ResourceDescriptor>, GraphError> {
            $each!(self, graph => graph.get_resource(resource_id).await)
        }

        async fn list_resources(&self, query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
            $each!(self, graph => graph.list_resources(query).await)
        }

        async fn get_resource_annotations(
            &self,
            resource_id: &ResourceId,
        ) -> Result<Vec<Annotation>, GraphError> {
            $each!(self, graph => graph.get_resource_annotations(resource_id).await)
        }

        async fn get_resource_referenced_by(
            &self,
            resource_id: &ResourceId,
            motivation: Option<Motivation>,
        ) -> Result<Vec<Annotation>, GraphError> {
            $each!(self, graph => graph.get_resource_referenced_by(resource_id, motivation).await)
        }

        async fn get_resource_connections(
            &self,
            resource_id: &ResourceId,
        ) -> Result<Vec<GraphConnection>, GraphError> {
            $each!(self, graph => graph.get_resource_connections(resource_id).await)
        }

        async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
            $each!(self, graph => graph.get_entity_type_stats().await)
        }
    };
}

impl GraphReader for GraphStoreDriver {
    reads!(each_store);
}

impl GraphReader for GraphReaderDriver {
    reads!(each_reader);
}

impl GraphDatabase for GraphStoreDriver {
    async fn create_resource(
        &self,
        resource: &ResourceDescriptor,
    ) -> Result<ResourceDescriptor, GraphError> {
        each_store!(self, store => store.create_resource(resource).await)
    }

    async fn update_resource(
        &self,
        resource_id: &ResourceId,
        change: &ResourceChange,
    ) -> Result<ResourceDescriptor, GraphError> {
        each_store!(self, store => store.update_resource(resource_id, change).await)
    }

    async fn delete_resource(&self, resource_id: &ResourceId) -> Result<(), GraphError> {
        each_store!(self, store => store.delete_resource(resource_id).await)
    }

    async fn create_annotation(&self, annotation: &Annotation) -> Result<Annotation, GraphError> {
        each_store!(self, store => store.create_annotation(annotation).await)
    }

    async fn get_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, GraphError> {
        each_store!(self, store => store.get_annotation(annotation_id).await)
    }

    async fn update_annotation(
        &self,
        annotation_id: &AnnotationId,
        updates: &Map<String, Value>,
    ) -> Result<Annotation, GraphError> {
        each_store!(self, store => store.update_annotation(annotation_id, updates).await)
    }

    async fn delete_annotation(&self, annotation_id: &AnnotationId) -> Result<(), GraphError> {
        each_store!(self, store => store.delete_annotation(annotation_id).await)
    }

    async fn clear_database(&self) -> Result<(), GraphError> {
        each_store!(self, store => store.clear_database().await)
    }
}
