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

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde_json::{Map, Value, json};

use crate::error::StructuredReadError;
use crate::structured::{kind, read_array, read_json};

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
    wrapped: bool,
    left_out: LeftOut,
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
    element_schema: &Map<String, Value>,
    dialect: Dialect,
) -> Result<ArraySchema, ElementSchemaError> {
    let element = rewritten(element_schema, "#", dialect)?;
    let array = json!({"type": "array", "items": element.sent});
    let wrapped = dialect == Dialect::ObjectRootAllRequired;
    Ok(ArraySchema {
        sent: if wrapped {
            json!({
                "type": "object",
                "properties": {WRAPPER: array},
                "required": [WRAPPER],
                "additionalProperties": false,
            })
        } else {
            array
        },
        wrapped,
        left_out: element.left_out,
    })
}

impl ArraySchema {
    /// The schema the provider is sent.
    pub fn sent(&self) -> &Value {
        &self.sent
    }

    /// The elements of the provider's answer `text`, each as a provider that
    /// takes the schema as written would have written it.
    ///
    /// Fails, carrying `stop_reason`, for text that is not JSON and for JSON
    /// that is not what was asked for. Neither is read as an empty array.
    /// Whether an element satisfies the schema is the caller's to check.
    pub fn read(&self, text: &str, stop_reason: &str) -> Result<Vec<Value>, StructuredReadError> {
        let elements = if self.wrapped {
            unwrapped(read_json(text, stop_reason)?)
                .map_err(|detail| StructuredReadError::new(&detail, stop_reason))?
        } else {
            read_array(text, stop_reason)?
        };
        Ok(elements
            .into_iter()
            .map(|element| restored(element, &self.left_out))
            .collect())
    }
}

/// The array in the object that was asked for, or why `answer` is not that
/// object.
fn unwrapped(answer: Value) -> Result<Vec<Value>, String> {
    let Value::Object(mut object) = answer else {
        return Err(format!(
            "parsed to {}, not the object asked for",
            kind(&answer)
        ));
    };
    match object.remove(WRAPPER) {
        Some(Value::Array(elements)) => Ok(elements),
        Some(other) => Err(format!(
            "`{WRAPPER}` parsed to {}, not an array",
            kind(&other)
        )),
        None => Err(format!("the object has no `{WRAPPER}`")),
    }
}

/// Where, in a value held to a rewritten schema, a null stands for a property
/// left out.
#[derive(Debug, Clone, PartialEq, Default)]
struct LeftOut {
    /// The properties of an object here that were optional, and take null.
    nulls: BTreeSet<String>,
    /// The same of what is under each property of an object here.
    properties: BTreeMap<String, LeftOut>,
    /// The same of each element of an array here.
    items: Option<Box<LeftOut>>,
}

/// `value` with each null that stands for a property left out taken out of
/// it, and nothing else changed. What is not shaped as its schema says is
/// left as it came.
fn restored(value: Value, left_out: &LeftOut) -> Value {
    match (value, &left_out.items) {
        (Value::Object(object), _) => object
            .into_iter()
            .filter(|(name, member)| !(member.is_null() && left_out.nulls.contains(name)))
            .map(|(name, member)| {
                let member = match left_out.properties.get(&name) {
                    Some(under) => restored(member, under),
                    None => member,
                };
                (name, member)
            })
            .collect(),
        (Value::Array(elements), Some(items)) => elements
            .into_iter()
            .map(|element| restored(element, items))
            .collect(),
        (value, _) => value,
    }
}

/// One schema as a provider is sent it.
struct Rewritten {
    sent: Map<String, Value>,
    types: Vec<String>,
    left_out: LeftOut,
}

const TYPES: [&str; 7] = [
    "array", "boolean", "integer", "null", "number", "object", "string",
];
// `description` says nothing a reply is held to, and goes with what it describes.
const KEYWORDS: [&str; 8] = [
    "type",
    "description",
    "enum",
    "const",
    "properties",
    "required",
    "additionalProperties",
    "items",
];
const OF_AN_OBJECT: [&str; 3] = ["properties", "required", "additionalProperties"];

/// `schema`, which is at `at` in the element schema, as `dialect` has it sent.
fn rewritten(
    schema: &Map<String, Value>,
    at: &str,
    dialect: Dialect,
) -> Result<Rewritten, ElementSchemaError> {
    let refused = |what: String| ElementSchemaError {
        what,
        at: at.to_owned(),
    };
    let types = checked(schema, dialect).map_err(refused)?;
    let is = |one: &str| types.iter().any(|named| named == one);

    // Cloned whole, so that each keyword rewritten below keeps its place.
    let mut sent = schema.clone();
    let mut left_out = LeftOut::default();

    if is("object") {
        let (properties, required) = of_an_object(schema).map_err(refused)?;
        let every_property_required = dialect == Dialect::ObjectRootAllRequired;
        let mut properties_sent = Map::new();
        for (name, stated) in properties {
            let here = format!("{at}/properties/{}", pointed(name));
            let made = rewritten(schema_in(stated, &here)?, &here, dialect)?;
            let of_it = if every_property_required && !required.contains(&name.as_str()) {
                if takes_null(&made) {
                    return Err(ElementSchemaError {
                        what: format!(
                            "the optional property `{name}` takes null of its own, and a null is \
                             what stands here for a property left out"
                        ),
                        at: here,
                    });
                }
                left_out.nulls.insert(name.clone());
                or_null(made.sent, &made.types)
            } else {
                made.sent.into()
            };
            left_out.properties.insert(name.clone(), made.left_out);
            properties_sent.insert(name.clone(), of_it);
        }
        if every_property_required {
            // In the order of the properties, which is the order a provider held to them writes them in.
            let every: Vec<&String> = properties.keys().collect();
            sent.insert("required".to_owned(), json!(every));
            sent.insert("additionalProperties".to_owned(), json!(false));
        }
        sent.insert("properties".to_owned(), properties_sent.into());
    }

    if is("array") {
        let items = schema
            .get("items")
            .ok_or_else(|| refused("an array that states no `items`".to_owned()))?;
        let here = format!("{at}/items");
        let elements = rewritten(schema_in(items, &here)?, &here, dialect)?;
        sent.insert("items".to_owned(), elements.sent.into());
        left_out.items = Some(Box::new(elements.left_out));
    }

    Ok(Rewritten {
        sent,
        types,
        left_out,
    })
}

/// `name` as a step of a JSON Pointer (RFC 6901 § 3).
fn pointed(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

fn schema_in<'a>(value: &'a Value, at: &str) -> Result<&'a Map<String, Value>, ElementSchemaError> {
    value.as_object().ok_or_else(|| ElementSchemaError {
        what: "a schema that is not a JSON object".to_owned(),
        at: at.to_owned(),
    })
}

/// The types `schema` names, where every keyword of it is one that is
/// rewritten, holds what it may, and stands beside its own type. Otherwise,
/// what in it does not.
fn checked(schema: &Map<String, Value>, dialect: Dialect) -> Result<Vec<String>, String> {
    if let Some(unknown) = schema
        .keys()
        .find(|keyword| !KEYWORDS.contains(&keyword.as_str()))
    {
        return Err(format!(
            "`{unknown}` is a keyword this package does not rewrite"
        ));
    }
    let types = types(schema)?;
    if schema.get("description").is_some_and(|it| !it.is_string()) {
        return Err("`description` is not text".to_owned());
    }
    let listed = schema.get("enum").map(|listed| match listed.as_array() {
        Some(listed) if !listed.is_empty() && listed.iter().all(is_scalar) => Ok(listed),
        _ => Err("`enum` is not a list of at least one string, number, boolean or null".to_owned()),
    });
    let listed = listed.transpose()?;
    let constant = schema.get("const");
    if constant.is_some_and(|constant| !is_scalar(constant)) {
        return Err("`const` is not a string, a number, a boolean or null".to_owned());
    }
    let is = |one: &str| types.iter().any(|named| named == one);
    if let Some(misplaced) = OF_AN_OBJECT
        .iter()
        .find(|&&keyword| schema.contains_key(keyword) && !is("object"))
    {
        return Err(format!(
            "`{misplaced}` on a schema whose `type` does not name object"
        ));
    }
    if schema.contains_key("items") && !is("array") {
        return Err("`items` on a schema whose `type` does not name array".to_owned());
    }
    // Last, so that a schema refused in every dialect is refused in the same words in this one.
    if dialect == Dialect::AsWrittenPlainEnums {
        if constant.is_some() {
            return Err(
                "`const` is a keyword the provider ignores, so no reply would be held to it"
                    .to_owned(),
            );
        }
        if listed.is_some_and(|listed| !listed.iter().all(|one| one.is_string() || one.is_number()))
        {
            return Err(
                "`enum` lists a value that is neither text nor a number, which the provider \
                 ignores, so no reply would be held to it"
                    .to_owned(),
            );
        }
    }
    Ok(types)
}

fn is_scalar(value: &Value) -> bool {
    !value.is_object() && !value.is_array()
}

/// The types `schema` names: one, or a list of them.
fn types(schema: &Map<String, Value>) -> Result<Vec<String>, String> {
    let stated = schema
        .get("type")
        .ok_or_else(|| "a schema that states no `type`".to_owned())?;
    let named = match stated {
        Value::Array(named) => named.as_slice(),
        one => std::slice::from_ref(one),
    };
    names(named)
        .filter(|types| !types.is_empty() && types.iter().all(|one| TYPES.contains(one)))
        .map(|types| types.into_iter().map(str::to_owned).collect())
        .ok_or_else(|| {
            format!(
                "`type` is not one of {}, or a list of them without repeats",
                TYPES.join(", ")
            )
        })
}

/// `listed` as names without repeats, or `None` where it is not that.
fn names(listed: &[Value]) -> Option<Vec<&str>> {
    let names: Vec<&str> = listed.iter().map(Value::as_str).collect::<Option<_>>()?;
    let once: BTreeSet<&str> = names.iter().copied().collect();
    (once.len() == names.len()).then_some(names)
}

/// The properties of `schema`, an object's, and those of them it requires: a
/// schema that states no `required` requires none.
fn of_an_object(schema: &Map<String, Value>) -> Result<(&Map<String, Value>, Vec<&str>), String> {
    let properties = schema
        .get("properties")
        .ok_or_else(|| "an object that states no `properties`".to_owned())?
        .as_object()
        .ok_or_else(|| "`properties` is not an object of schemas".to_owned())?;
    if schema
        .get("additionalProperties")
        .is_some_and(|stated| *stated != Value::Bool(false))
    {
        return Err("`additionalProperties` is not false".to_owned());
    }
    let Some(stated) = schema.get("required") else {
        return Ok((properties, Vec::new()));
    };
    let required = stated
        .as_array()
        .and_then(|listed| names(listed))
        .ok_or_else(|| "`required` is not a list of names without repeats".to_owned())?;
    match required
        .iter()
        .find(|name| !properties.contains_key(**name))
    {
        Some(absent) => Err(format!(
            "`required` names `{absent}`, which `properties` does not have"
        )),
        None => Ok((properties, required)),
    }
}

/// Whether null satisfies the schema as its writer wrote it.
fn takes_null(made: &Rewritten) -> bool {
    made.types.iter().any(|named| named == "null")
        && made
            .sent
            .get("enum")
            .and_then(Value::as_array)
            .is_none_or(|listed| listed.contains(&Value::Null))
        && made.sent.get("const").is_none_or(Value::is_null)
}

/// The schema of what satisfies `sent`, which names `types`, or is null.
///
/// A schema that states its type and no more takes null as one more type. One
/// that states more is one of two, itself or null: null added to its types
/// alone would leave its `enum` or its `const` refusing the null.
fn or_null(mut sent: Map<String, Value>, types: &[String]) -> Value {
    if sent
        .keys()
        .all(|keyword| keyword == "type" || keyword == "description")
    {
        let types: Vec<&str> = types.iter().map(String::as_str).chain(["null"]).collect();
        sent.insert("type".to_owned(), json!(types));
        return sent.into();
    }
    json!({"anyOf": [sent, {"type": "null"}]})
}
