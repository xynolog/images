//! What a detection asks a model to answer in.

use std::sync::LazyLock;

use serde_json::{Map, Value};

static NOTHING: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);

/// What one call of a `mark` job asks for an array of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerFormat {
    Highlighting,
    Commenting,
    Assessing,
    Linking,
    Tagging,
    Count,
}

impl AnswerFormat {
    /// The JSON Schema of one element of the array.
    pub fn element(self) -> &'static Map<String, Value> {
        &NOTHING
    }
}
