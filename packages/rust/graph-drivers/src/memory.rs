//! The in-memory store: a graph held in the process, for tests.
//!
//! It is the store Protocol's store table runs against with no server, and
//! the one every test of a service can use. It cannot be shared between
//! processes, so no deployment is configured with it.
//!
//! Nothing here needs serializing, and everything goes through the codec all
//! the same: a resource and an annotation are kept as the codec reads back
//! what it stores of them, and a change to either is made through the codec.
//! A store that kept what it was handed would answer with what no database
//! holds, and hide from every test that runs here what the real stores do.
//!
//! A link is the body's own: a link to a resource the graph does not hold is
//! kept, answered by what links to that resource, and followed once that
//! resource is stored. A listing, the order annotations are answered in and
//! the count of entity types are `xynolog_graph::listing`'s.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use serde_json::{Map, Value};
use xynolog::annotations::{body_source, target_source};
use xynolog::types::{Annotation, AnnotationId, Motivation, ResourceDescriptor, ResourceId};
use xynolog_graph::codec::{
    decode_resource, encode_resource, intended_graph_annotation, updated_annotation,
};
use xynolog_graph::listing::{entity_type_counts, newest_first, query_resources};
use xynolog_graph::store::{
    EntityTypeCount, GraphConnection, GraphDatabase, GraphError, GraphReader, ResourceChange,
    ResourceListing, ResourceQuery,
};

/// What the graph holds, each by its id.
#[derive(Debug, Default)]
struct Held {
    resources: BTreeMap<ResourceId, ResourceDescriptor>,
    annotations: BTreeMap<AnnotationId, Annotation>,
}

impl Held {
    /// The references on a resource that link to a resource the graph
    /// holds, by the resource each links to.
    fn links_from(&self, resource_id: &ResourceId) -> BTreeMap<ResourceId, Vec<Annotation>> {
        let mut links: BTreeMap<ResourceId, Vec<Annotation>> = BTreeMap::new();
        for annotation in self.annotations.values() {
            if annotation.motivation != Motivation::Linking
                || target_source(&annotation.target) != resource_id
            {
                continue;
            }
            if let Some(linked) = body_source(annotation.body.as_ref())
                .filter(|linked| self.resources.contains_key(*linked))
            {
                links
                    .entry(linked.clone())
                    .or_default()
                    .push(annotation.clone());
            }
        }
        links
    }
}

/// A graph in the process's memory: its resources and its annotations, each
/// as the codec reads it back. See the module's documentation.
#[derive(Debug, Default)]
pub struct MemoryGraphDatabase {
    held: Mutex<Held>,
}

impl MemoryGraphDatabase {
    /// A store that holds nothing.
    pub fn new() -> Self {
        Self::default()
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held
            .lock()
            .expect("no holder of the store's lock panicked")
    }
}

impl GraphReader for MemoryGraphDatabase {
    /// There is nothing to reach.
    async fn connect(&self) -> Result<(), GraphError> {
        Ok(())
    }

    async fn disconnect(&self) -> Result<(), GraphError> {
        Ok(())
    }

    async fn get_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceDescriptor>, GraphError> {
        Ok(self.held().resources.get(resource_id).cloned())
    }

    async fn list_resources(&self, query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
        let resources: Vec<ResourceDescriptor> = self.held().resources.values().cloned().collect();
        query_resources(resources, query)
    }

    async fn get_resource_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<Annotation>, GraphError> {
        let on_it = self
            .held()
            .annotations
            .values()
            .filter(|annotation| target_source(&annotation.target) == resource_id)
            .cloned()
            .collect();
        newest_first(on_it)
    }

    async fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        motivation: Option<Motivation>,
    ) -> Result<Vec<Annotation>, GraphError> {
        let linking = self
            .held()
            .annotations
            .values()
            .filter(|annotation| {
                body_source(annotation.body.as_ref()) == Some(resource_id)
                    && motivation.is_none_or(|motivation| annotation.motivation == motivation)
            })
            .cloned()
            .collect();
        newest_first(linking)
    }

    async fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<GraphConnection>, GraphError> {
        let held = self.held();
        held.links_from(resource_id)
            .into_iter()
            .map(|(linked, annotations)| {
                Ok(GraphConnection {
                    bidirectional: held.links_from(&linked).contains_key(resource_id),
                    target_resource: held.resources[&linked].clone(),
                    annotations: newest_first(annotations)?,
                })
            })
            .collect()
    }

    async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
        Ok(entity_type_counts(self.held().resources.values()))
    }
}

impl GraphDatabase for MemoryGraphDatabase {
    async fn create_resource(
        &self,
        resource: &ResourceDescriptor,
    ) -> Result<ResourceDescriptor, GraphError> {
        let stored = decode_resource(&encode_resource(resource)?)?;
        self.held()
            .resources
            .insert(stored.id.clone(), stored.clone());
        Ok(stored)
    }

    async fn update_resource(
        &self,
        resource_id: &ResourceId,
        change: &ResourceChange,
    ) -> Result<ResourceDescriptor, GraphError> {
        let mut held = self.held();
        let Some(current) = held.resources.get(resource_id) else {
            return Err(GraphError::ResourceAbsent(resource_id.clone()));
        };
        let mut changed = current.clone();
        if let Some(archived) = change.archived() {
            changed.archived = Some(archived);
        }
        if let Some(entity_types) = change.entity_types() {
            changed.entity_types = Some(entity_types.to_vec());
        }
        let updated = decode_resource(&encode_resource(&changed)?)?;
        held.resources.insert(resource_id.clone(), updated.clone());
        Ok(updated)
    }

    /// The annotations on the resource go with it. Another resource's
    /// annotation that links here is that resource's, and stays.
    async fn delete_resource(&self, resource_id: &ResourceId) -> Result<(), GraphError> {
        let mut held = self.held();
        held.resources.remove(resource_id);
        held.annotations
            .retain(|_, annotation| target_source(&annotation.target) != resource_id);
        Ok(())
    }

    async fn create_annotation(&self, annotation: &Annotation) -> Result<Annotation, GraphError> {
        let stored = intended_graph_annotation(annotation)?;
        let mut held = self.held();
        let on = target_source(&stored.target);
        if !held.resources.contains_key(on) {
            return Err(GraphError::ResourceAbsent(on.clone()));
        }
        held.annotations.insert(stored.id.clone(), stored.clone());
        Ok(stored)
    }

    async fn get_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, GraphError> {
        Ok(self.held().annotations.get(annotation_id).cloned())
    }

    async fn update_annotation(
        &self,
        annotation_id: &AnnotationId,
        updates: &Map<String, Value>,
    ) -> Result<Annotation, GraphError> {
        let mut held = self.held();
        let Some(current) = held.annotations.get(annotation_id) else {
            return Err(GraphError::AnnotationAbsent(annotation_id.clone()));
        };
        let updated = updated_annotation(current, updates)?;
        held.annotations
            .insert(annotation_id.clone(), updated.clone());
        Ok(updated)
    }

    async fn delete_annotation(&self, annotation_id: &AnnotationId) -> Result<(), GraphError> {
        self.held().annotations.remove(annotation_id);
        Ok(())
    }

    async fn clear_database(&self) -> Result<(), GraphError> {
        let mut held = self.held();
        held.resources.clear();
        held.annotations.clear();
        Ok(())
    }
}
