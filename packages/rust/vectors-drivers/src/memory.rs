//! The in-memory store: an index held in the process, for tests.

use std::collections::BTreeMap;

use serde_json::Value;
use xynolog::types::{AnnotationId, ResourceId};
use xynolog_vectors::store::{
    AnnotationPayload, AnnotationStamp, Declined, EmbeddingChunk, ResourceStamp, SearchOptions,
    StoreError, VectorReader, VectorSearchResult, VectorStore,
};

/// An index in the process's memory.
#[derive(Debug, Default)]
pub struct MemoryVectorStore {}

impl MemoryVectorStore {
    pub fn new() -> Self {
        Self {}
    }
}

impl VectorReader for MemoryVectorStore {
    async fn search_resources(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        todo!("{embedding:?} {options:?}")
    }

    async fn search_annotations(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        todo!("{embedding:?} {options:?}")
    }

    async fn search_by_resource(
        &self,
        resource_id: &ResourceId,
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        todo!("{resource_id} {options:?}")
    }

    async fn get_resource_stamp(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceStamp>, StoreError> {
        todo!("{resource_id}")
    }
}

impl VectorStore for MemoryVectorStore {
    async fn upsert_resource_vectors(
        &self,
        resource_id: &ResourceId,
        chunks: &[EmbeddingChunk],
        content_checksum: &str,
        media_type: &str,
        entity_types: &[String],
        machine_read: bool,
    ) -> Result<(), StoreError> {
        todo!(
            "{resource_id} {chunks:?} {content_checksum} {media_type} {entity_types:?} {machine_read}"
        )
    }

    async fn update_resource_entity_types(
        &self,
        resource_id: &ResourceId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        todo!("{resource_id} {entity_types:?}")
    }

    async fn upsert_annotation_vector(
        &self,
        embedding: &[f64],
        payload: &AnnotationPayload,
    ) -> Result<(), StoreError> {
        todo!("{embedding:?} {payload:?}")
    }

    async fn update_annotation_entity_types(
        &self,
        annotation_id: &AnnotationId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        todo!("{annotation_id} {entity_types:?}")
    }

    async fn delete_resource_vectors(&self, resource_id: &ResourceId) -> Result<(), StoreError> {
        todo!("{resource_id}")
    }

    async fn delete_annotation_vector(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<(), StoreError> {
        todo!("{annotation_id}")
    }

    async fn delete_annotation_vectors_for_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<(), StoreError> {
        todo!("{resource_id}")
    }

    async fn decline_resource(
        &self,
        resource_id: &ResourceId,
        declined: &Declined,
    ) -> Result<(), StoreError> {
        todo!("{resource_id} {declined:?}")
    }

    async fn make_anew(&self, stamp: &BTreeMap<String, Value>) -> Result<(), StoreError> {
        todo!("{stamp:?}")
    }

    async fn count(&self) -> Result<u64, StoreError> {
        todo!()
    }

    async fn list_resource_stamps(
        &self,
    ) -> Result<BTreeMap<ResourceId, ResourceStamp>, StoreError> {
        todo!()
    }

    async fn list_annotation_stamps(
        &self,
    ) -> Result<BTreeMap<AnnotationId, AnnotationStamp>, StoreError> {
        todo!()
    }

    async fn list_declined(&self) -> Result<BTreeMap<ResourceId, Declined>, StoreError> {
        todo!()
    }

    async fn index_stamp(&self) -> Result<Option<BTreeMap<String, Value>>, StoreError> {
        todo!()
    }
}
