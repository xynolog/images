//! A graph of the tests' own, which the fold's table is folded into: what a
//! store holds, by way of `xynolog_graph::codec` and nothing else. A resource
//! and an annotation are kept as the codec reads back what it stores of
//! them, and an annotation's update is the codec's `updated_annotation`.
//!
//! It is the one store these tests can have until `xynolog-graph-drivers` is
//! in the workspace. Then they fold into its `MemoryGraphDatabase`, which
//! Protocol's store table holds, and this goes.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use xynolog::annotations::target_source;
use xynolog::types::{Annotation, AnnotationId, ResourceDescriptor, ResourceId};
use xynolog_graph::codec::{
    decode_resource, encode_resource, intended_graph_annotation, updated_annotation,
};
use xynolog_graph::store::ResourceChange;
use xynolog_weaver_follow::fold::Write;

/// What the graph holds, each by its id.
#[derive(Debug, Default)]
pub struct Graph {
    resources: BTreeMap<ResourceId, ResourceDescriptor>,
    annotations: BTreeMap<AnnotationId, Annotation>,
}

impl Graph {
    pub fn resource(&self, resource_id: &ResourceId) -> Option<&ResourceDescriptor> {
        self.resources.get(resource_id)
    }

    pub fn annotation(&self, annotation_id: &AnnotationId) -> Option<&Annotation> {
        self.annotations.get(annotation_id)
    }

    /// Write what the fold answers. Refused, in the words of what refused
    /// it, where a store refuses: a change to a resource or an update of an
    /// annotation the graph does not hold, an annotation on a resource it
    /// does not hold, and whatever the codec refuses.
    pub fn write(&mut self, write: Write) -> Result<(), String> {
        match write {
            Write::StoreResource(resource) => self.store_resource(&resource),
            Write::ChangeResource(resource_id, change) => {
                let mut changed = self
                    .resources
                    .get(&resource_id)
                    .ok_or_else(|| format!("the graph holds no resource {resource_id}"))?
                    .clone();
                match change {
                    ResourceChange::Archived(archived) => changed.archived = Some(archived),
                    ResourceChange::EntityTypes(entity_types) => {
                        changed.entity_types = Some(entity_types);
                    }
                }
                self.store_resource(&changed)
            }
            Write::StoreAnnotation(annotation) => {
                let on = target_source(&annotation.target);
                if !self.resources.contains_key(on) {
                    return Err(format!("the graph holds no resource {on}"));
                }
                let stored = intended_graph_annotation(&annotation)
                    .map_err(|refused| refused.to_string())?;
                self.annotations.insert(stored.id.clone(), stored);
                Ok(())
            }
            Write::UpdateAnnotation(annotation_id, updates) => {
                let current = self
                    .annotations
                    .get(&annotation_id)
                    .ok_or_else(|| format!("the graph holds no annotation {annotation_id}"))?;
                let updated =
                    updated_annotation(current, &updates).map_err(|refused| refused.to_string())?;
                self.annotations.insert(annotation_id, updated);
                Ok(())
            }
            Write::DeleteAnnotation(annotation_id) => {
                self.annotations.remove(&annotation_id);
                Ok(())
            }
        }
    }

    fn store_resource(&mut self, resource: &ResourceDescriptor) -> Result<(), String> {
        let stored = encode_resource(resource)
            .and_then(|properties| decode_resource(&properties))
            .map_err(|refused| refused.to_string())?;
        self.resources.insert(stored.id.clone(), stored);
        Ok(())
    }

    /// What the graph holds, as the table states a graph: its resources, and
    /// the annotations on them, each as the wire writes it.
    pub fn held(&self) -> Value {
        let annotations: Vec<&Annotation> = self
            .annotations
            .values()
            .filter(|annotation| {
                self.resources
                    .contains_key(target_source(&annotation.target))
            })
            .collect();
        json!({
            "resources": self.resources.values().collect::<Vec<_>>(),
            "annotations": annotations,
        })
    }
}
