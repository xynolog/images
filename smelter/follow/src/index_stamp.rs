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
use std::fmt;
use std::io;
use std::path::PathBuf;

use serde_json::{Value, json};
use xynolog::types::{
    EmbeddingConfig, SmelterChunking, SmelterHealthIndexStamp, SmelterHealthIndexStampEmbedding,
};
use xynolog_service::follower::Cursors;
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

/// Why an index could not be held to its stamp.
#[derive(Debug)]
pub enum NotHeld {
    /// The index did not do what it was asked.
    Index(StoreError),
    /// The cursors kept in the file at `path` could not be forgotten.
    Cursors { path: PathBuf, failed: io::Error },
}

impl fmt::Display for NotHeld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotHeld::Index(failed) => failed.fmt(f),
            NotHeld::Cursors { path, failed } => {
                write!(
                    f,
                    "cannot forget the cursors at {}: {failed}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for NotHeld {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            NotHeld::Index(failed) => Some(failed),
            NotHeld::Cursors { failed, .. } => Some(failed),
        }
    }
}

impl From<StoreError> for NotHeld {
    fn from(failed: StoreError) -> NotHeld {
        NotHeld::Index(failed)
    }
}

/// Hold a connected index to `stamp`: where it states another, or none,
/// forget the cursors and make it again, empty. Answers whether it was made
/// again.
///
/// It can fail, or be given up, at any point. An index being made again
/// states its stamp before it is whole, and the next start does not make it
/// again. The cursors are forgotten first, so that start has none, and starts
/// every resource by a reconcile.
///
/// Called before anything is followed: nothing is applied to an index that is
/// about to be made again.
pub async fn hold_to<S: VectorStore>(
    index: &S,
    stamp: &SmelterHealthIndexStamp,
    cursors: &Cursors,
) -> Result<bool, NotHeld> {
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
        xynolog_logging::info(
            "The vector index is new: it states what makes it",
            json!({"stamp": stamp}),
        );
    } else {
        xynolog_logging::warn(
            "The vector index was not made as this Smelter makes one: it is made again, and every resource indexed again",
            json!({"stated": stated, "stamp": stamp}),
        );
    }
    cursors
        .keep(&BTreeMap::new())
        .map_err(|failed| NotHeld::Cursors {
            path: cursors.path().to_owned(),
            failed,
        })?;
    index.make_anew(&stamp).await?;
    xynolog_logging::info(
        "The index was made anew: the cursors are forgotten, and every resource is started by a reconcile",
        json!({}),
    );
    Ok(true)
}
