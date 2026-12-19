//! An element schema, rewritten for a provider to hold its reply to, and the
//! provider's answer read back.
//!
//! A caller states the JSON Schema of one element, and asks for an array of
//! them. Providers differ in what schema they take. Most take an array at the
//! root and the element as it is written. One (OpenAI's strict mode) takes
//! only an object at the root, with every property of every object required:
//! there the array is the one property of an object, and a property the
//! caller left optional takes null as well. One more (Google's Gemini API)
//! takes a schema as it is written and holds a reply to less of it: it
//! ignores a `const`, and an `enum` of anything but text and numbers, and
//! says nothing. There a schema that states either is refused.
//!
//! `array_schema` makes what one of them is sent together with the reading
//! back of what it answers: the array taken out of its object, and each null
//! that stands for a property left out taken out of its element, so that an
//! element reads the same whichever provider wrote it.
//!
//! A keyword that is not known here is refused by its name, and never passed
//! through: what a provider does with a keyword it was not expected to see is
//! not known.

use std::fmt;

use serde_json::{Map, Value};

use crate::error::StructuredReadError;

/// The one property of the object that holds the array, where a provider
/// takes only an object at the root.
pub const WRAPPER: &str = "elements";

/// How a provider takes a schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// An array at the root, and the element schema as the caller wrote it.
    AsWritten,
    /// The same, for a provider that ignores a `const`, and an `enum` that
    /// lists more than text and numbers: a schema that states either is
    /// refused, since no reply would be held to it.
    AsWrittenPlainEnums,
    /// An object at the root that holds the array, every property of every
    /// object in `required`, one that was optional taking null as well, and
    /// `additionalProperties: false` on every object.
    ObjectRootAllRequired,
}

/// What a provider is sent for an array of elements, and the reading back of
/// what it answers.
#[derive(Debug, Clone, PartialEq)]
pub struct ArraySchema {
    sent: Value,
}

/// An element schema that is not rewritten: what in it is not, and the JSON
/// Pointer of where. It is the caller's schema that is at fault, and no
/// provider is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementSchemaError {
    what: String,
    at: String,
}

impl fmt::Display for ElementSchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ElementSchemaError { what, at } = self;
        write!(
            f,
            "The element schema cannot be rewritten: {what} (at {at})"
        )
    }
}

impl std::error::Error for ElementSchemaError {}

/// What a provider that takes schemas in `dialect` is sent for an array of
/// elements of `element_schema`.
pub fn array_schema(
    _element_schema: &Map<String, Value>,
    _dialect: Dialect,
) -> Result<ArraySchema, ElementSchemaError> {
    todo!()
}

impl ArraySchema {
    /// The schema the provider is sent.
    pub fn sent(&self) -> &Value {
        &self.sent
    }

    /// The elements of the provider's answer `text`, each as a provider that
    /// takes the schema as written would have written it.
    pub fn read(&self, _text: &str, _stop_reason: &str) -> Result<Vec<Value>, StructuredReadError> {
        todo!()
    }
}
