//! The store and the reader a service's configuration names.
//!
//! A configuration states which graph, as Protocol's `GraphConfig`. A store
//! or a reader is made without dialling anything: it reaches its database
//! when it is connected. A kind of store this build was made without is
//! refused, by the name of its feature. A configuration names where its
//! password is, never the password: the caller reads it and hands it in.
//!
//! A reader is a `GraphReaderDriver`, which has the reads and no write, and
//! hands out nothing that writes: a service holding one cannot write to the
//! graph, and the compiler, not trust, holds it.

use std::fmt;

use serde_json::{Map, Value};
use xynolog::types::{
    Annotation, AnnotationId, ConversationId, GraphConfig, Motivation, ResourceDescriptor,
    ResourceId,
};
use xynolog_graph::store::{
    AddedTurn, EntityTypeCount, GraphConnection, GraphConversation, GraphDatabase, GraphError,
    GraphReader, Reference, ResourceChange, ResourceListing, ResourceQuery,
};

#[cfg(feature = "janusgraph")]
use crate::gremlin::store::{JanusGraphDatabase, JanusGraphReader};
use crate::memory::MemoryGraphDatabase;
#[cfg(feature = "neo4j")]
use crate::neo4j::{Neo4jGraphDatabase, Neo4jGraphReader};

/// Why no store or reader was made of a configuration.
#[derive(Debug)]
pub enum FactoryError {
    /// The configuration names a kind of store this build was made without:
    /// the feature of that name is off.
    FeatureOff(&'static str),
    /// A store that signs in was handed no password.
    Missing(&'static str),
    /// The configuration names no database a store can reach.
    Unreachable(GraphError),
}

impl fmt::Display for FactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FactoryError::FeatureOff(feature) => write!(
                f,
                "the configuration names the {feature} store, and this build was made without the `{feature}` feature"
            ),
            FactoryError::Missing(said) => f.write_str(said),
            FactoryError::Unreachable(failed) => failed.fmt(f),
        }
    }
}

impl std::error::Error for FactoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FactoryError::Unreachable(failed) => Some(failed),
            FactoryError::FeatureOff(_) | FactoryError::Missing(_) => None,
        }
    }
}

/// The store a configuration names.
pub enum GraphStoreDriver {
    Memory(MemoryGraphDatabase),
    #[cfg(feature = "neo4j")]
    Neo4j(Neo4jGraphDatabase),
    #[cfg(feature = "janusgraph")]
    JanusGraph(JanusGraphDatabase),
}

/// The reader a configuration names: the reads of a graph, and no write.
pub struct GraphReaderDriver(Reader);

/// Each kind of reader, out of reach of whoever holds one: a store's
/// writes cannot be had back from it.
enum Reader {
    /// A graph of its own that nothing writes to.
    Memory(MemoryGraphDatabase),
    #[cfg(feature = "neo4j")]
    Neo4j(Neo4jGraphReader),
    #[cfg(feature = "janusgraph")]
    JanusGraph(JanusGraphReader),
}

/// The password a Neo4j is signed in to with: refused where there is none.
#[cfg(feature = "neo4j")]
fn neo4j_password(password: Option<&str>) -> Result<&str, FactoryError> {
    password
        .filter(|password| !password.is_empty())
        .ok_or(FactoryError::Missing(
            "a password is required for the neo4j store",
        ))
}

/// The store of the graph `config` names, not yet connected: nothing is
/// dialled until it is. `password` is what the graph is signed in to with,
/// and `None` for one that takes none: a Neo4j takes one, and is refused
/// without it; a JanusGraph takes none.
pub fn create_graph_database(
    config: &GraphConfig,
    password: Option<&str>,
) -> Result<GraphStoreDriver, FactoryError> {
    match config {
        GraphConfig::MemoryGraphConfig(_) => {
            Ok(GraphStoreDriver::Memory(MemoryGraphDatabase::new()))
        }
        #[cfg(feature = "neo4j")]
        GraphConfig::Neo4jGraphConfig(neo4j) => {
            Neo4jGraphDatabase::new(neo4j, neo4j_password(password)?)
                .map(GraphStoreDriver::Neo4j)
                .map_err(FactoryError::Unreachable)
        }
        #[cfg(not(feature = "neo4j"))]
        GraphConfig::Neo4jGraphConfig(_) => {
            let _ = password;
            Err(FactoryError::FeatureOff("neo4j"))
        }
        #[cfg(feature = "janusgraph")]
        GraphConfig::JanusGraphConfig(janusgraph) => JanusGraphDatabase::new(janusgraph)
            .map(GraphStoreDriver::JanusGraph)
            .map_err(FactoryError::Unreachable),
        #[cfg(not(feature = "janusgraph"))]
        GraphConfig::JanusGraphConfig(_) => Err(FactoryError::FeatureOff("janusgraph")),
    }
}

/// The reader of the graph `config` names, not yet connected: nothing is
/// dialled until it is. A reader makes nothing in its database. A reader in
/// memory is a graph of its own, held in the process, that nothing writes
/// to: it answers every read with nothing. `password` is as the store's.
pub fn create_graph_reader(
    config: &GraphConfig,
    password: Option<&str>,
) -> Result<GraphReaderDriver, FactoryError> {
    match config {
        GraphConfig::MemoryGraphConfig(_) => Ok(GraphReaderDriver(Reader::Memory(
            MemoryGraphDatabase::new(),
        ))),
        #[cfg(feature = "neo4j")]
        GraphConfig::Neo4jGraphConfig(neo4j) => {
            Neo4jGraphReader::new(neo4j, neo4j_password(password)?)
                .map(|reader| GraphReaderDriver(Reader::Neo4j(reader)))
                .map_err(FactoryError::Unreachable)
        }
        #[cfg(not(feature = "neo4j"))]
        GraphConfig::Neo4jGraphConfig(_) => {
            let _ = password;
            Err(FactoryError::FeatureOff("neo4j"))
        }
        #[cfg(feature = "janusgraph")]
        GraphConfig::JanusGraphConfig(janusgraph) => JanusGraphReader::new(janusgraph)
            .map(|reader| GraphReaderDriver(Reader::JanusGraph(reader)))
            .map_err(FactoryError::Unreachable),
        #[cfg(not(feature = "janusgraph"))]
        GraphConfig::JanusGraphConfig(_) => Err(FactoryError::FeatureOff("janusgraph")),
    }
}

/// Ask whichever store it is.
macro_rules! each_store {
    ($driver:expr, $store:ident => $asked:expr) => {
        match $driver {
            GraphStoreDriver::Memory($store) => $asked,
            #[cfg(feature = "neo4j")]
            GraphStoreDriver::Neo4j($store) => $asked,
            #[cfg(feature = "janusgraph")]
            GraphStoreDriver::JanusGraph($store) => $asked,
        }
    };
}

/// Ask whichever reader it is.
macro_rules! each_reader {
    ($driver:expr, $reader:ident => $asked:expr) => {
        match &$driver.0 {
            Reader::Memory($reader) => $asked,
            #[cfg(feature = "neo4j")]
            Reader::Neo4j($reader) => $asked,
            #[cfg(feature = "janusgraph")]
            Reader::JanusGraph($reader) => $asked,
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
        ) -> Result<Vec<Reference>, GraphError> {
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

    async fn store_turn(&self, turn: &AddedTurn) -> Result<(), GraphError> {
        each_store!(self, store => store.store_turn(turn).await)
    }

    async fn give_texts(
        &self,
        conversation_id: &ConversationId,
        given: &[ResourceId],
    ) -> Result<(), GraphError> {
        each_store!(self, store => store.give_texts(conversation_id, given).await)
    }

    async fn get_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> Result<Option<GraphConversation>, GraphError> {
        each_store!(self, store => store.get_conversation(conversation_id).await)
    }

    async fn delete_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> Result<(), GraphError> {
        each_store!(self, store => store.delete_conversation(conversation_id).await)
    }

    async fn clear_database(&self) -> Result<(), GraphError> {
        each_store!(self, store => store.clear_database().await)
    }
}
