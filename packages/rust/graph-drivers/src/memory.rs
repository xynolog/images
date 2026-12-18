//! The in-memory store: a graph held in the process, for tests. A stub: it
//! keeps nothing it is handed.

use serde_json::{Map, Value};
use xynolog::types::{Annotation, AnnotationId, Motivation, ResourceDescriptor, ResourceId};
use xynolog_graph::store::{
    EntityTypeCount, GraphConnection, GraphDatabase, GraphError, GraphReader, ResourceChange,
    ResourceListing, ResourceQuery,
};

/// A graph that keeps nothing.
#[derive(Debug, Default)]
pub struct MemoryGraphDatabase;

impl MemoryGraphDatabase {
    /// A store that holds nothing.
    pub fn new() -> Self {
        Self
    }
}

impl GraphReader for MemoryGraphDatabase {
    async fn connect(&self) -> Result<(), GraphError> {
        Ok(())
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

    async fn list_resources(&self, _query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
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

impl GraphDatabase for MemoryGraphDatabase {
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
