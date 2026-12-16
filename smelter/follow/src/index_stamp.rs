//! What made a Smelter's index: the stamp an index is held to when the
//! Smelter starts.
//!
//! A point's vector is of one embedding model, and a resource's points are its
//! text as two numbers cut it. An index made by another model, or cut another
//! way, is searched wrongly and shows nothing of it: its points look the
//! same. So an index states what made it, and a Smelter that starts compares
//! that with what it is configured to make one by. Where they differ, or the
//! index states nothing, the index is made again, empty, and the reconcile
//! that follows fills it whole (protocol/contract/SMELTER.md § Boot).
//!
//! The stamp states the embedding provider's type and its model, and the two
//! numbers a text is cut by. It does not state where the model is served,
//! which changes no vector.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use xynolog::types::{
    EmbeddingConfig, SmelterChunking, SmelterHealthIndexStamp, SmelterHealthIndexStampEmbedding,
};
use xynolog_observability::logging;
use xynolog_vectors::store::{StoreError, VectorStore};

/// The stamp of an index made by `embedding` and cut by `chunking`: which
/// provider's which model embeds, and how a text is cut.
pub fn stamp_of(
    embedding: &EmbeddingConfig,
    chunking: &SmelterChunking,
) -> SmelterHealthIndexStamp {
    let (kind, model) = match embedding {
        EmbeddingConfig::OllamaEmbeddingConfig(ollama) => (ollama.r#type.as_str(), &ollama.model),
        EmbeddingConfig::VoyageEmbeddingConfig(voyage) => (voyage.r#type.as_str(), &voyage.model),
    };
    SmelterHealthIndexStamp {
        embedding: SmelterHealthIndexStampEmbedding {
            r#type: kind.to_owned(),
            model: model.clone(),
        },
        chunking: chunking.clone(),
    }
}

/// A stamp as an index states it: the members of its JSON object.
pub fn written(stamp: &SmelterHealthIndexStamp) -> BTreeMap<String, Value> {
    match serde_json::to_value(stamp) {
        Ok(Value::Object(members)) => members.into_iter().collect(),
        other => panic!("a stamp writes as a JSON object, and wrote {other:?}"),
    }
}

/// Hold a connected index to `stamp`: where it states another, or none, make
/// it again, empty. Answers whether it was made again.
///
/// Called before anything is followed: nothing is applied to an index that is
/// about to be made again.
pub async fn hold_to<S: VectorStore>(
    index: &S,
    stamp: &SmelterHealthIndexStamp,
) -> Result<bool, StoreError> {
    // The stamp speaks for the index as a whole, and says only what made its vectors. The stores a
    // knowledge base is kept in are managed apart from each other: its record, each collection of this
    // index, the anchored-text store. One that is restored from a copy or cleared while the others are
    // not is out of step with them, and no stamp says so. Whether the index holds what the record holds
    // now is the reconcile's to find.
    let stamp = written(stamp);
    let stated = index.index_stamp().await?;
    if stated.as_ref() == Some(&stamp) {
        return Ok(false);
    }
    if stated.is_none() && index.count().await? == 0 {
        logging::info(
            "The vector index is new: it states what makes it",
            json!({"stamp": stamp}),
        );
    } else {
        logging::warn(
            "The vector index was not made as this Smelter makes one: it is made again, and every resource indexed again",
            json!({"stated": stated, "stamp": stamp}),
        );
    }
    index.make_anew(&stamp).await?;
    Ok(true)
}
