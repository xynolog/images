//! The store, the reader and the provider a service's configuration names.
//!
//! A configuration states which index and which provider, as Protocol's
//! `VectorsConfig` and `EmbeddingConfig`. A secret is never in it: the
//! document names the environment variable that holds one, and whoever reads
//! the environment hands the secret here. A kind of driver this build was
//! made without, by turning its feature off, is refused with the feature's
//! name.
//!
//! A reader is a `VectorReaderDriver`, which has the reads and no write, and
//! hands out nothing that writes: a service holding one cannot write to the
//! index, and the compiler, not trust, holds it.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;
use xynolog::types::{AnnotationId, EmbeddingConfig, KbDid, ResourceId, VectorsConfig};
use xynolog_vectors::embedding::EmbeddingError;
#[cfg(any(feature = "ollama", feature = "voyage"))]
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::{
    AnnotationPayload, AnnotationStamp, Declined, Dimensions, EmbeddingChunk, ResourceStamp,
    SearchOptions, StoreError, VectorReader, VectorSearchResult, VectorStore,
};

use crate::memory::MemoryVectorStore;
#[cfg(feature = "ollama")]
use crate::ollama::OllamaEmbeddingProvider;
#[cfg(feature = "qdrant")]
use crate::qdrant::{QdrantVectorReader, QdrantVectorStore};
#[cfg(feature = "voyage")]
use crate::voyage::VoyageEmbeddingProvider;

/// Why no driver was made of a configuration.
#[derive(Debug)]
pub enum FactoryError {
    /// The configuration names a kind of driver this build was made
    /// without: the feature of that name is off.
    FeatureOff(&'static str),
    /// A driver that takes a secret was handed none.
    Missing(&'static str),
    /// The index could not be reached, or refused what connecting asked.
    Store(StoreError),
    /// The provider could not be made ready to ask.
    Embedding(EmbeddingError),
}

impl fmt::Display for FactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FactoryError::FeatureOff(feature) => write!(
                f,
                "the configuration names the {feature} driver, and this build was made without the `{feature}` feature"
            ),
            FactoryError::Missing(said) => f.write_str(said),
            FactoryError::Store(failed) => failed.fmt(f),
            FactoryError::Embedding(failed) => failed.fmt(f),
        }
    }
}

impl std::error::Error for FactoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FactoryError::Store(failed) => Some(failed),
            FactoryError::Embedding(failed) => Some(failed),
            FactoryError::FeatureOff(_) | FactoryError::Missing(_) => None,
        }
    }
}

/// The store a configuration names.
pub enum VectorStoreDriver {
    Memory(MemoryVectorStore),
    #[cfg(feature = "qdrant")]
    Qdrant(QdrantVectorStore),
}

/// The reader a configuration names: the reads of an index, and no write.
pub struct VectorReaderDriver(Reader);

/// Each kind of reader, out of reach of whoever holds one: a store's writes
/// cannot be had back from it.
enum Reader {
    /// An index of its own that nothing writes to.
    Memory(MemoryVectorStore),
    #[cfg(feature = "qdrant")]
    Qdrant(QdrantVectorReader),
}

/// The provider a configuration names.
pub enum EmbeddingDriver {
    #[cfg(feature = "ollama")]
    Ollama(OllamaEmbeddingProvider),
    #[cfg(feature = "voyage")]
    Voyage(VoyageEmbeddingProvider),
}

/// The token a Qdrant is asked with: refused as `missing` says where there
/// is none.
#[cfg(feature = "qdrant")]
fn qdrant_token<'t>(
    token: Option<&'t str>,
    missing: &'static str,
) -> Result<&'t str, FactoryError> {
    token
        .filter(|token| !token.is_empty())
        .ok_or(FactoryError::Missing(missing))
}

/// The store of the index `config` names, of the knowledge base whose DID
/// is `kb`, connected. `token` is what the index takes, and `None` for one
/// that takes none: a Qdrant takes one, and is refused without it.
/// `dimensions` answers how wide the provider's vectors are: a store that
/// has to make its index asks it, and one in memory never does.
pub async fn create_vector_store(
    config: &VectorsConfig,
    kb: &KbDid,
    token: Option<&str>,
    dimensions: Dimensions,
) -> Result<VectorStoreDriver, FactoryError> {
    match config {
        VectorsConfig::MemoryVectorsConfig(_) => {
            Ok(VectorStoreDriver::Memory(MemoryVectorStore::new()))
        }
        #[cfg(feature = "qdrant")]
        VectorsConfig::QdrantVectorsConfig(qdrant) => {
            let token = qdrant_token(token, "a token is required for the qdrant store")?;
            let store =
                QdrantVectorStore::connect(&qdrant.host, qdrant.port, kb, token, dimensions)
                    .await
                    .map_err(FactoryError::Store)?;
            Ok(VectorStoreDriver::Qdrant(store))
        }
        #[cfg(not(feature = "qdrant"))]
        VectorsConfig::QdrantVectorsConfig(_) => {
            let _ = (kb, token, dimensions);
            Err(FactoryError::FeatureOff("qdrant"))
        }
    }
}

/// The reader of the index `config` names, of the knowledge base whose DID
/// is `kb`, connected. A reader makes nothing in its index, so it is told no
/// width. A reader in memory is an index of its own, held in the process,
/// that nothing writes to: it answers every search with nothing. `token` is
/// as the store's.
pub async fn create_vector_reader(
    config: &VectorsConfig,
    kb: &KbDid,
    token: Option<&str>,
) -> Result<VectorReaderDriver, FactoryError> {
    match config {
        VectorsConfig::MemoryVectorsConfig(_) => {
            Ok(VectorReaderDriver(Reader::Memory(MemoryVectorStore::new())))
        }
        #[cfg(feature = "qdrant")]
        VectorsConfig::QdrantVectorsConfig(qdrant) => {
            let token = qdrant_token(token, "a token is required for the qdrant reader")?;
            let reader = QdrantVectorReader::connect(&qdrant.host, qdrant.port, kb, token)
                .await
                .map_err(FactoryError::Store)?;
            Ok(VectorReaderDriver(Reader::Qdrant(reader)))
        }
        #[cfg(not(feature = "qdrant"))]
        VectorsConfig::QdrantVectorsConfig(_) => {
            let _ = (kb, token);
            Err(FactoryError::FeatureOff("qdrant"))
        }
    }
}

/// The provider `config` names, for the model it names. Nothing is asked of
/// it until a text is embedded. `api_key` is `None` for a provider that
/// takes none: Voyage takes one, and is refused without it.
pub fn create_embedding_provider(
    config: &EmbeddingConfig,
    api_key: Option<&str>,
) -> Result<EmbeddingDriver, FactoryError> {
    match config {
        #[cfg(feature = "ollama")]
        EmbeddingConfig::OllamaEmbeddingConfig(ollama) => {
            let provider = OllamaEmbeddingProvider::new(&ollama.model, &ollama.base_url)
                .map_err(FactoryError::Embedding)?;
            Ok(EmbeddingDriver::Ollama(provider))
        }
        #[cfg(not(feature = "ollama"))]
        EmbeddingConfig::OllamaEmbeddingConfig(_) => Err(FactoryError::FeatureOff("ollama")),
        #[cfg(feature = "voyage")]
        EmbeddingConfig::VoyageEmbeddingConfig(voyage) => {
            let api_key =
                api_key
                    .filter(|api_key| !api_key.is_empty())
                    .ok_or(FactoryError::Missing(
                        "an API key is required for the voyage provider",
                    ))?;
            let provider = VoyageEmbeddingProvider::new(&voyage.model, &voyage.endpoint, api_key)
                .map_err(FactoryError::Embedding)?;
            Ok(EmbeddingDriver::Voyage(provider))
        }
        #[cfg(not(feature = "voyage"))]
        EmbeddingConfig::VoyageEmbeddingConfig(_) => {
            let _ = api_key;
            Err(FactoryError::FeatureOff("voyage"))
        }
    }
}

/// Ask whichever store it is.
macro_rules! each_store {
    ($driver:expr, $store:ident => $asked:expr) => {
        match $driver {
            VectorStoreDriver::Memory($store) => $asked,
            #[cfg(feature = "qdrant")]
            VectorStoreDriver::Qdrant($store) => $asked,
        }
    };
}

/// Ask whichever reader it is.
macro_rules! each_reader {
    ($driver:expr, $reader:ident => $asked:expr) => {
        match &$driver.0 {
            Reader::Memory($reader) => $asked,
            #[cfg(feature = "qdrant")]
            Reader::Qdrant($reader) => $asked,
        }
    };
}

/// The reads every store and every reader makes, by the one it is.
macro_rules! reads {
    ($each:ident) => {
        async fn search_resources(
            &self,
            embedding: &[f64],
            options: &SearchOptions,
        ) -> Result<Vec<VectorSearchResult>, StoreError> {
            $each!(self, index => index.search_resources(embedding, options).await)
        }

        async fn search_annotations(
            &self,
            embedding: &[f64],
            options: &SearchOptions,
        ) -> Result<Vec<VectorSearchResult>, StoreError> {
            $each!(self, index => index.search_annotations(embedding, options).await)
        }

        async fn search_by_resource(
            &self,
            resource_id: &ResourceId,
            options: &SearchOptions,
        ) -> Result<Vec<VectorSearchResult>, StoreError> {
            $each!(self, index => index.search_by_resource(resource_id, options).await)
        }

        async fn get_resource_stamp(
            &self,
            resource_id: &ResourceId,
        ) -> Result<Option<ResourceStamp>, StoreError> {
            $each!(self, index => index.get_resource_stamp(resource_id).await)
        }

        async fn get_declined(
            &self,
            resource_id: &ResourceId,
        ) -> Result<Option<Declined>, StoreError> {
            $each!(self, index => index.get_declined(resource_id).await)
        }
    };
}

impl VectorReader for VectorStoreDriver {
    reads!(each_store);
}

impl VectorReader for VectorReaderDriver {
    reads!(each_reader);
}

impl VectorStore for VectorStoreDriver {
    async fn upsert_resource_vectors(
        &self,
        resource_id: &ResourceId,
        chunks: &[EmbeddingChunk],
        content_checksum: &str,
        media_type: &str,
        entity_types: &[String],
        machine_read: bool,
    ) -> Result<(), StoreError> {
        each_store!(self, store => {
            store
                .upsert_resource_vectors(resource_id, chunks, content_checksum, media_type, entity_types, machine_read)
                .await
        })
    }

    async fn update_resource_entity_types(
        &self,
        resource_id: &ResourceId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        each_store!(self, store => store.update_resource_entity_types(resource_id, entity_types).await)
    }

    async fn upsert_annotation_vector(
        &self,
        embedding: &[f64],
        payload: &AnnotationPayload,
    ) -> Result<(), StoreError> {
        each_store!(self, store => store.upsert_annotation_vector(embedding, payload).await)
    }

    async fn update_annotation_entity_types(
        &self,
        annotation_id: &AnnotationId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        each_store!(self, store => store.update_annotation_entity_types(annotation_id, entity_types).await)
    }

    async fn delete_resource_vectors(&self, resource_id: &ResourceId) -> Result<(), StoreError> {
        each_store!(self, store => store.delete_resource_vectors(resource_id).await)
    }

    async fn delete_annotation_vector(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<(), StoreError> {
        each_store!(self, store => store.delete_annotation_vector(annotation_id).await)
    }

    async fn delete_annotation_vectors_for_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<(), StoreError> {
        each_store!(self, store => store.delete_annotation_vectors_for_resource(resource_id).await)
    }

    async fn decline_resource(
        &self,
        resource_id: &ResourceId,
        declined: &Declined,
    ) -> Result<(), StoreError> {
        each_store!(self, store => store.decline_resource(resource_id, declined).await)
    }

    async fn make_anew(&self, stamp: &BTreeMap<String, Value>) -> Result<(), StoreError> {
        each_store!(self, store => store.make_anew(stamp).await)
    }

    async fn count(&self) -> Result<u64, StoreError> {
        each_store!(self, store => store.count().await)
    }

    async fn list_resource_stamps(
        &self,
    ) -> Result<BTreeMap<ResourceId, ResourceStamp>, StoreError> {
        each_store!(self, store => store.list_resource_stamps().await)
    }

    async fn list_annotation_stamps(
        &self,
    ) -> Result<BTreeMap<AnnotationId, AnnotationStamp>, StoreError> {
        each_store!(self, store => store.list_annotation_stamps().await)
    }

    async fn list_declined(&self) -> Result<BTreeMap<ResourceId, Declined>, StoreError> {
        each_store!(self, store => store.list_declined().await)
    }

    async fn index_stamp(&self) -> Result<Option<BTreeMap<String, Value>>, StoreError> {
        each_store!(self, store => store.index_stamp().await)
    }
}

// A build without either provider has none to ask.
#[cfg(any(feature = "ollama", feature = "voyage"))]
impl EmbeddingProvider for EmbeddingDriver {
    async fn embed_query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        match self {
            #[cfg(feature = "ollama")]
            EmbeddingDriver::Ollama(provider) => provider.embed_query(text).await,
            #[cfg(feature = "voyage")]
            EmbeddingDriver::Voyage(provider) => provider.embed_query(text).await,
        }
    }

    async fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        match self {
            #[cfg(feature = "ollama")]
            EmbeddingDriver::Ollama(provider) => provider.embed_documents(texts).await,
            #[cfg(feature = "voyage")]
            EmbeddingDriver::Voyage(provider) => provider.embed_documents(texts).await,
        }
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        match self {
            #[cfg(feature = "ollama")]
            EmbeddingDriver::Ollama(provider) => provider.dimensions().await,
            #[cfg(feature = "voyage")]
            EmbeddingDriver::Voyage(provider) => provider.dimensions().await,
        }
    }
}
