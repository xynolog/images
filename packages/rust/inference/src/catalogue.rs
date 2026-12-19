//! The model catalogue: what models.dev says of the models of Google, OpenAI
//! and Together, read from the file an image carries.
//!
//! Some providers' APIs do not state what a model can take. OpenAI's states
//! no limits, and none of the three says whether a model holds a reply to a
//! schema, how its thinking is turned down, or whether it takes a
//! temperature. models.dev (<https://models.dev>) is an open database that
//! does, kept by its maintainers from each provider's documentation, so a
//! fact read here is that reading's word and not the provider's, and is as
//! old as the file.
//!
//! The file is made by `catalogue/generate-model-catalogue.mjs`, which says
//! what it holds. Nothing here knows where a file is, and nothing is filled
//! in: a member that is missing, one that is not known and a word that is
//! not known are each refused, so a catalogue that changed its shape is met
//! here and not in a request.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A catalogue, read: each provider's models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalogue {
    /// When the database was as the file has it, in the file's words.
    pub generated_at: String,
    pub google: Models,
    pub openai: Models,
    pub together: Models,
}

/// One provider's models, each by the id the provider's API takes. A dated
/// snapshot of a model (`gpt-5-2025-08-07`) is an id of its own, and has no
/// entry unless the catalogue lists it.
pub type Models = BTreeMap<String, ModelFacts>;

/// What the catalogue says of a model, as one provider serves it. What it
/// does not state is `None`, which is not `Some(false)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFacts {
    /// The whole window, shared by what the model reads and what it writes.
    pub context_tokens: u64,
    /// The most it writes. It is not held to be less than the window.
    pub max_output_tokens: u64,
    /// Whether it takes a temperature.
    pub accepts_temperature: Option<bool>,
    /// Whether it holds a reply to a JSON Schema.
    pub structured_output: Option<bool>,
    /// Whether its thinking has a switch that turns it off.
    pub thinking_off: bool,
    /// The efforts its thinking can be set to, as the catalogue lists
    /// them, which is not from least to most for every model. Empty where it
    /// lists none.
    pub efforts: Vec<Effort>,
    /// The fewest tokens of thinking it can be given, where its
    /// thinking is set by a number of them.
    pub least_budget: Option<u64>,
}

/// How much a model thinks, from least to most, by the word each provider's
/// API takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

/// Why a file gave no catalogue. Each names the file, and what is wrong is
/// its source.
#[derive(Debug)]
pub enum CatalogueError {
    Unread {
        path: PathBuf,
        cause: io::Error,
    },
    /// The generator writes a model to a line, so the line the cause names is
    /// the model's.
    NotOne {
        path: PathBuf,
        cause: serde_json::Error,
    },
}

impl fmt::Display for CatalogueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CatalogueError::Unread { path, .. } => {
                write!(f, "{} cannot be read", path.display())
            }
            CatalogueError::NotOne { path, .. } => {
                write!(f, "{} is not a model catalogue", path.display())
            }
        }
    }
}

impl std::error::Error for CatalogueError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CatalogueError::Unread { cause, .. } => Some(cause),
            CatalogueError::NotOne { cause, .. } => Some(cause),
        }
    }
}

/// The catalogue in the file at `path`.
pub fn read_catalogue(_path: &Path) -> Result<Catalogue, CatalogueError> {
    todo!()
}
