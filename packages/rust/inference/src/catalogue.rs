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
use std::fs;
use std::io;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};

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
    /// The most it reads, where the catalogue states it: some read less than
    /// their window.
    pub max_input_tokens: Option<u64>,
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

/// The word for it.
impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.serialize(f)
    }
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
pub fn read_catalogue(path: &Path) -> Result<Catalogue, CatalogueError> {
    let text = fs::read(path).map_err(|cause| CatalogueError::Unread {
        path: path.to_owned(),
        cause,
    })?;
    let File {
        generated_at,
        providers,
        ..
    } = serde_json::from_slice(&text).map_err(|cause| CatalogueError::NotOne {
        path: path.to_owned(),
        cause,
    })?;
    Ok(Catalogue {
        generated_at,
        google: providers.google.models,
        openai: providers.openai.models,
        together: providers.togetherai.models,
    })
}

// The file, member by member. One no caller reads is an `IgnoredAny`: it has to be there, and may say anything.
// The package, its version and its licence are the record of where the data came from. `reasoning`, `status` and a
// budget's `max` no reader reads.

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct File {
    #[serde(rename = "package")]
    _package: IgnoredAny,
    #[serde(rename = "version")]
    _version: IgnoredAny,
    generated_at: String,
    #[serde(rename = "license")]
    _license: IgnoredAny,
    providers: Providers,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Providers {
    google: Listed,
    openai: Listed,
    togetherai: Listed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listed {
    models: Models,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    limit: Limit,
    #[serde(rename = "reasoning")]
    _reasoning: IgnoredAny,
    #[serde(deserialize_with = "or_null")]
    reasoning_options: Option<Vec<ReasoningOption>>,
    #[serde(rename = "status")]
    _status: IgnoredAny,
    #[serde(deserialize_with = "or_null")]
    structured_output: Option<bool>,
    #[serde(deserialize_with = "or_null")]
    temperature: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limit {
    context: NonZeroU64,
    #[serde(deserialize_with = "or_null")]
    input: Option<NonZeroU64>,
    output: NonZeroU64,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ReasoningOption {
    Effort {
        values: Vec<Effort>,
    },
    // With braces: serde takes any member beside the tag of a variant that has none.
    Toggle {},
    BudgetTokens {
        // -1 is the catalogue's word for a budget the model sets itself.
        #[serde(deserialize_with = "or_null")]
        min: Option<i64>,
        #[serde(rename = "max")]
        _max: IgnoredAny,
    },
}

/// A member that is there, and null where nothing is stated. Without this
/// serde reads one that is missing as null.
fn or_null<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(deserializer)
}

impl<'de> Deserialize<'de> for ModelFacts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ModelFacts, D::Error> {
        let entry = Entry::deserialize(deserializer)?;
        let mut facts = ModelFacts {
            context_tokens: entry.limit.context.get(),
            max_input_tokens: entry.limit.input.map(NonZeroU64::get),
            max_output_tokens: entry.limit.output.get(),
            accepts_temperature: entry.temperature,
            structured_output: entry.structured_output,
            thinking_off: false,
            efforts: Vec::new(),
            least_budget: None,
        };
        for option in entry.reasoning_options.into_iter().flatten() {
            match option {
                ReasoningOption::Toggle {} => facts.thinking_off = true,
                ReasoningOption::Effort { values } => facts.efforts.extend(values),
                ReasoningOption::BudgetTokens { min, .. } => {
                    let least = min.and_then(|min| u64::try_from(min).ok());
                    facts.least_budget = facts.least_budget.into_iter().chain(least).min();
                }
            }
        }
        Ok(facts)
    }
}
