//! What a detection asks a model to answer in: the element Protocol's
//! `specs/src/worker/answer-formats.json` states for it.
//!
//! A provider that holds a reply to a schema writes an element's members in
//! the order the schema states its properties, so each element is the
//! table's as it is written, in its order.

use std::sync::LazyLock;

use serde_json::{Map, Value};
use xynolog::service_tables::worker_answer_formats;
use xynolog::types::WorkerAnswerFormats;

static TABLE: LazyLock<WorkerAnswerFormats> = LazyLock::new(|| {
    worker_answer_formats().expect("the SDK holds the table of what a detection is answered in")
});

/// What one call of a `mark` job asks for an array of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerFormat {
    /// A passage. No `prefix` or `suffix` is required of it, nor of any
    /// other: required, a model writes an empty one where it would have left
    /// the member out.
    Highlighting,
    /// A passage, and what the model says of it.
    Commenting,
    /// A passage, and the model's judgement of it.
    Assessing,
    /// A mention, and the entity type it is of.
    Linking,
    /// A passage. Its category is the one the call was for, and the model
    /// writes none.
    Tagging,
    /// How many mentions a piece holds: the one element of a count's reply.
    /// Asked for in words, a model began about a quarter of its answers with
    /// a sentence, and ran out of its tokens before the number.
    Count,
}

impl AnswerFormat {
    /// The table's name for it: a motivation a `mark` job takes, or `count`.
    fn name(self) -> &'static str {
        match self {
            AnswerFormat::Highlighting => "highlighting",
            AnswerFormat::Commenting => "commenting",
            AnswerFormat::Assessing => "assessing",
            AnswerFormat::Linking => "linking",
            AnswerFormat::Tagging => "tagging",
            AnswerFormat::Count => "count",
        }
    }

    /// The JSON Schema of one element of the array.
    pub fn element(self) -> &'static Map<String, Value> {
        let name = self.name();
        TABLE
            .formats
            .iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("worker/answer-formats.json states no element for {name}"))
            .element
            .as_object()
            .unwrap_or_else(|| {
                panic!("worker/answer-formats.json states {name}'s element as no schema object")
            })
    }
}
