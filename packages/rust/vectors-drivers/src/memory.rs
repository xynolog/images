//! The in-memory store: an index held in the process, for tests.
//!
//! It is the store both tables' cases run against with no server, and the
//! one every test of a service can use. It cannot be shared between
//! processes, so no deployment is configured with it.
//!
//! A point is kept under its key, as its vector and its payload, and the
//! payload is the one `xynolog_vectors::payload` builds. A stamp, a search
//! result and what a filter reads all come from that payload, as they do
//! from a Qdrant's. A store that kept what it was handed and answered from
//! that would answer what no index holds.
//!
//! What is remembered of a declined resource is no point: it has no vector
//! and no text, and nothing searches it. It is kept as it was given, under
//! its resource. The index's stamp is kept whole.
//!
//! A search compares its vector with every point: nothing is approximate,
//! and a search by a resource's own vectors misses no resource. No
//! collection is made, so the store is told no width: it holds vectors as
//! wide as it is handed, and refuses to compare two that are not as wide as
//! each other. Points that score the same are answered in the order they
//! were written, and a resource put again is written last.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use indexmap::IndexMap;
use serde_json::{Map, Value};
use xynolog::types::{AnnotationId, InvalidIdentifier, ResourceId};
use xynolog_vectors::merge::merge_by_resource;
use xynolog_vectors::payload::{
    annotation_key, annotation_of, annotation_payload, annotation_stamp_of, chunk_key,
    chunk_payload, resource_of, result_of, stamp_of,
};
use xynolog_vectors::store::{
    AnnotationPayload, AnnotationStamp, Declined, EmbeddingChunk, ResourceStamp, SearchFilter,
    SearchOptions, StoreError, VectorReader, VectorSearchResult, VectorStore,
};

/// One point of the index: its vector, and what it says of itself.
#[derive(Debug, Clone)]
struct Point {
    vector: Vec<f64>,
    payload: Map<String, Value>,
}

/// What the index holds, each in the order it was written.
#[derive(Debug, Default)]
struct Held {
    resources: IndexMap<String, Point>,
    annotations: IndexMap<String, Point>,
    declined: BTreeMap<ResourceId, Declined>,
    stamp: Option<BTreeMap<String, Value>>,
}

/// An index in the process's memory: of resources' chunks, of annotations,
/// and of what is remembered of each declined resource. See the module's
/// documentation.
#[derive(Debug, Default)]
pub struct MemoryVectorStore {
    held: Mutex<Held>,
}

impl MemoryVectorStore {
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

fn unread(invalid: InvalidIdentifier) -> StoreError {
    StoreError::Payload(invalid.to_string())
}

/// The cosine of the angle between two vectors, however long either is: 0
/// where one is all zeros, and so points no way.
fn cosine(one: &[f64], other: &[f64]) -> Result<f64, StoreError> {
    if one.len() != other.len() {
        return Err(StoreError::Widths {
            one: one.len(),
            other: other.len(),
        });
    }
    let length = |vector: &[f64]| {
        vector
            .iter()
            .map(|number| number * number)
            .sum::<f64>()
            .sqrt()
    };
    let lengths = length(one) * length(other);
    if lengths == 0.0 {
        return Ok(0.0);
    }
    // Summed from +0.0, so that two vectors at right angles score 0 and not -0.
    let product = one
        .iter()
        .zip(other)
        .fold(0.0, |sum, (left, right)| sum + left * right);
    Ok(product / lengths)
}

/// Whether a search may answer a point: every member the filter states holds
/// of the point's payload.
fn passes(payload: &Map<String, Value>, wanted: Option<&SearchFilter>) -> Result<bool, StoreError> {
    let Some(wanted) = wanted else {
        return Ok(true);
    };
    let resource = resource_of(payload).map_err(unread)?;
    let entity_types = stamp_of(payload).entity_types;
    let lists = |listed: &[String]| {
        listed
            .iter()
            .any(|entity_type| entity_types.contains(entity_type))
    };
    Ok(wanted
        .resource_id
        .as_ref()
        .is_none_or(|named| resource.as_ref() == Some(named))
        && wanted
            .exclude_resource_id
            .as_ref()
            .is_none_or(|named| resource.as_ref() != Some(named))
        && wanted.motivation.is_none_or(|motivation| {
            payload.get("motivation") == Some(&Value::from(motivation.as_str()))
        })
        && (wanted.entity_types.is_empty() || lists(&wanted.entity_types))
        && !lists(&wanted.exclude_entity_types))
}

/// The points nearest `embedding` that the filter and the threshold leave,
/// best first, up to the limit. A point that scores exactly the threshold
/// is answered.
fn nearest<'a>(
    points: impl Iterator<Item = &'a Point>,
    embedding: &[f64],
    options: &SearchOptions,
) -> Result<Vec<VectorSearchResult>, StoreError> {
    let mut kept = Vec::new();
    for point in points {
        if !passes(&point.payload, options.filter.as_ref())? {
            continue;
        }
        let score = cosine(embedding, &point.vector)?;
        if options
            .score_threshold
            .is_none_or(|threshold| score >= threshold)
        {
            kept.push((score, point));
        }
    }
    // A stable sort: points that score the same stay in the order they were written.
    kept.sort_by(|one, other| other.0.total_cmp(&one.0));
    kept.into_iter()
        .take(options.limit)
        .map(|(score, point)| result_of(&point.payload, score))
        .collect()
}

/// Take from `points` every point whose payload names one resource.
fn take(points: &mut IndexMap<String, Point>, resource_id: &ResourceId) -> Result<(), StoreError> {
    let mut of_it = Vec::new();
    for (key, point) in points.iter() {
        if resource_of(&point.payload).map_err(unread)?.as_ref() == Some(resource_id) {
            of_it.push(key.clone());
        }
    }
    for key in of_it {
        points.shift_remove(&key);
    }
    Ok(())
}

impl VectorReader for MemoryVectorStore {
    async fn search_resources(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        nearest(self.held().resources.values(), embedding, options)
    }

    async fn search_annotations(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        nearest(self.held().annotations.values(), embedding, options)
    }

    async fn search_by_resource(
        &self,
        resource_id: &ResourceId,
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        let held = self.held();
        let mut own = Vec::new();
        for point in held.resources.values() {
            if resource_of(&point.payload).map_err(unread)?.as_ref() == Some(resource_id) {
                own.push(&point.vector);
            }
        }
        if own.is_empty() {
            return Ok(Vec::new());
        }
        // The resource itself is never answered, whatever the caller's filter says of it.
        let others = SearchFilter {
            exclude_resource_id: Some(resource_id.clone()),
            ..options.filter.clone().unwrap_or_default()
        };
        let mut hits = Vec::new();
        for point in held.resources.values() {
            if !passes(&point.payload, Some(&others))? {
                continue;
            }
            let mut best = f64::NEG_INFINITY;
            for vector in &own {
                best = best.max(cosine(vector, &point.vector)?);
            }
            if options
                .score_threshold
                .is_none_or(|threshold| best >= threshold)
            {
                hits.push(result_of(&point.payload, best)?);
            }
        }
        let mut merged = merge_by_resource(hits);
        merged.truncate(options.limit);
        Ok(merged)
    }

    async fn get_resource_stamp(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceStamp>, StoreError> {
        for point in self.held().resources.values() {
            if resource_of(&point.payload).map_err(unread)?.as_ref() == Some(resource_id) {
                return Ok(Some(stamp_of(&point.payload)));
            }
        }
        Ok(None)
    }

    async fn get_declined(&self, resource_id: &ResourceId) -> Result<Option<Declined>, StoreError> {
        Ok(self.held().declined.get(resource_id).cloned())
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
        let mut held = self.held();
        take(&mut held.resources, resource_id)?;
        held.declined.remove(resource_id);
        for chunk in chunks {
            let payload = chunk_payload(
                resource_id,
                chunk,
                content_checksum,
                media_type,
                entity_types,
                machine_read,
            );
            let point = Point {
                vector: chunk.embedding.clone(),
                payload,
            };
            held.resources
                .insert(chunk_key(resource_id, chunk.chunk_index), point);
        }
        Ok(())
    }

    async fn update_resource_entity_types(
        &self,
        resource_id: &ResourceId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        for point in self.held().resources.values_mut() {
            if resource_of(&point.payload).map_err(unread)?.as_ref() == Some(resource_id) {
                point
                    .payload
                    .insert("entityTypes".into(), Value::from(entity_types.to_vec()));
            }
        }
        Ok(())
    }

    async fn upsert_annotation_vector(
        &self,
        embedding: &[f64],
        payload: &AnnotationPayload,
    ) -> Result<(), StoreError> {
        let key = annotation_key(&payload.annotation_id);
        let mut held = self.held();
        // Taken first, so that an annotation put again is written last.
        held.annotations.shift_remove(&key);
        let point = Point {
            vector: embedding.to_vec(),
            payload: annotation_payload(payload),
        };
        held.annotations.insert(key, point);
        Ok(())
    }

    async fn update_annotation_entity_types(
        &self,
        annotation_id: &AnnotationId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        if let Some(point) = self
            .held()
            .annotations
            .get_mut(&annotation_key(annotation_id))
        {
            point
                .payload
                .insert("entityTypes".into(), Value::from(entity_types.to_vec()));
        }
        Ok(())
    }

    async fn delete_resource_vectors(&self, resource_id: &ResourceId) -> Result<(), StoreError> {
        let mut held = self.held();
        take(&mut held.resources, resource_id)?;
        held.declined.remove(resource_id);
        Ok(())
    }

    async fn delete_annotation_vector(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<(), StoreError> {
        self.held()
            .annotations
            .shift_remove(&annotation_key(annotation_id));
        Ok(())
    }

    async fn delete_annotation_vectors_for_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<(), StoreError> {
        take(&mut self.held().annotations, resource_id)
    }

    async fn decline_resource(
        &self,
        resource_id: &ResourceId,
        declined: &Declined,
    ) -> Result<(), StoreError> {
        let mut held = self.held();
        take(&mut held.resources, resource_id)?;
        held.declined.insert(resource_id.clone(), declined.clone());
        Ok(())
    }

    async fn make_anew(&self, stamp: &BTreeMap<String, Value>) -> Result<(), StoreError> {
        *self.held() = Held {
            stamp: Some(stamp.clone()),
            ..Held::default()
        };
        Ok(())
    }

    async fn count(&self) -> Result<u64, StoreError> {
        let held = self.held();
        let points = held.resources.len() + held.annotations.len();
        Ok(u64::try_from(points).expect("a count of points held in memory fits a u64"))
    }

    async fn list_resource_stamps(
        &self,
    ) -> Result<BTreeMap<ResourceId, ResourceStamp>, StoreError> {
        let mut stamps = BTreeMap::new();
        for point in self.held().resources.values() {
            if let Some(resource_id) = resource_of(&point.payload).map_err(unread)? {
                // Every point of a resource says the same of it: the first one is its stamp.
                stamps
                    .entry(resource_id)
                    .or_insert_with(|| stamp_of(&point.payload));
            }
        }
        Ok(stamps)
    }

    async fn list_annotation_stamps(
        &self,
    ) -> Result<BTreeMap<AnnotationId, AnnotationStamp>, StoreError> {
        let mut stamps = BTreeMap::new();
        for point in self.held().annotations.values() {
            if let Some(annotation_id) = annotation_of(&point.payload).map_err(unread)? {
                let stamp = annotation_stamp_of(&point.payload).map_err(unread)?;
                stamps.insert(annotation_id, stamp);
            }
        }
        Ok(stamps)
    }

    async fn list_declined(&self) -> Result<BTreeMap<ResourceId, Declined>, StoreError> {
        Ok(self.held().declined.clone())
    }

    async fn index_stamp(&self) -> Result<Option<BTreeMap<String, Value>>, StoreError> {
        Ok(self.held().stamp.clone())
    }
}
