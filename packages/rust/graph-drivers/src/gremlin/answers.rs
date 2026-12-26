//! What a Gremlin server answers a statement, read into plain values.
//!
//! JanusGraph answers in typed GraphSON 3.0, the one JSON it serves as
//! shipped: an envelope whose `result.data` is a `g:List` of what the
//! statement's last traversal answered. A list, a set, a map and a number
//! each come typed, as `{"@type", "@value"}`; a map is a flat list of keys
//! and values. Text, a boolean and null come bare.
//!
//! Every statement answers plain values: a vertex as its `valueMap()`, never
//! as itself. An element is refused here by its type: a server that answers
//! one reads its properties after the request's transaction is committed,
//! and leaves the transaction that read open on its worker thread, holding
//! locks the next write on that thread then waits for.

use std::collections::BTreeMap;

use serde_json::{Map, Number, Value};
use xynolog::types::{Annotation, ConversationId, ResourceDescriptor};
use xynolog_graph::codec::{
    HeldTurn, decode_annotation, decode_conversation, decode_held_conversation, decode_resource,
};
use xynolog_graph::store::{GraphConversation, GraphError};

use super::indexes::Held;
use super::unspelled;

/// Every result in an answer's envelope, each as a plain value.
pub(crate) fn results(envelope: &Value) -> Result<Vec<Value>, GraphError> {
    let data = envelope
        .pointer("/result/data")
        .ok_or_else(|| GraphError::Answered(format!("an answer held no result: {envelope}")))?;
    match plain(data)? {
        Value::Array(results) => Ok(results),
        other => Err(GraphError::Answered(format!(
            "an answer's results were {other}, where they are a list"
        ))),
    }
}

/// A typed GraphSON value, as the plain value it is.
fn plain(typed: &Value) -> Result<Value, GraphError> {
    match typed {
        Value::Object(typed) => match (typed.get("@type"), typed.get("@value")) {
            (Some(Value::String(kind)), Some(value)) => of_type(kind, value),
            _ => Err(GraphError::Answered(format!(
                "an answer held {}, which is no typed value",
                Value::Object(typed.clone())
            ))),
        },
        Value::Array(_) => Err(GraphError::Answered(format!(
            "an answer held the untyped list {typed}"
        ))),
        bare => Ok(bare.clone()),
    }
}

fn of_type(kind: &str, value: &Value) -> Result<Value, GraphError> {
    match (kind, value) {
        ("g:List" | "g:Set", Value::Array(items)) => items
            .iter()
            .map(plain)
            .collect::<Result<_, _>>()
            .map(Value::Array),
        ("g:Map", Value::Array(flat)) => {
            if flat.len() % 2 != 0 {
                return Err(GraphError::Answered(format!(
                    "a map was answered with a key and no value: {value}"
                )));
            }
            flat.chunks(2)
                .map(|pair| match plain(&pair[0])? {
                    Value::String(key) => Ok((key, plain(&pair[1])?)),
                    other => Err(GraphError::Answered(format!(
                        "a map was answered with the key {other}, where a key is text"
                    ))),
                })
                .collect::<Result<_, _>>()
                .map(Value::Object)
        }
        ("g:Int32" | "g:Int64", Value::Number(number)) => Ok(Value::Number(number.clone())),
        ("g:Double" | "g:Float", Value::Number(number)) => number
            .as_f64()
            .and_then(Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| GraphError::Answered(format!("{value} is no number"))),
        (other, _) => Err(GraphError::Answered(format!(
            "the server answered a {other}, where a statement answers plain values"
        ))),
    }
}

/// A vertex's properties, as its `valueMap()` answers them: each by the
/// codec's name, and as its one value. A property is `single`, so a list
/// of other than one value is refused.
fn properties(vertex: &Value) -> Result<Map<String, Value>, GraphError> {
    let Value::Object(held) = vertex else {
        return Err(GraphError::Answered(format!(
            "a vertex's properties were answered as {vertex}"
        )));
    };
    held.iter()
        .map(|(kept, values)| match values {
            Value::Array(values) if values.len() == 1 => {
                Ok((unspelled(kept).to_owned(), values[0].clone()))
            }
            other => Err(GraphError::Answered(format!(
                "a vertex's {kept} was answered as {other}, where it holds one value"
            ))),
        })
        .collect()
}

/// The resource a vertex is. Its entity types are kept as their JSON text.
pub(crate) fn resource(vertex: &Value) -> Result<ResourceDescriptor, GraphError> {
    let mut properties = properties(vertex)?;
    if let Some(Value::String(kept)) = properties.get("entityTypes") {
        let listed = serde_json::from_str(kept).map_err(|failed| {
            GraphError::Answered(format!(
                "a resource's entity types were kept as {kept}, which is no JSON: {failed}"
            ))
        })?;
        properties.insert("entityTypes".to_owned(), listed);
    }
    Ok(decode_resource(&properties)?)
}

/// The properties of a vertex whose row is text alone: one that is not text
/// is refused.
fn texts(vertex: &Value) -> Result<BTreeMap<String, String>, GraphError> {
    properties(vertex)?
        .into_iter()
        .map(|(name, value)| match value {
            Value::String(text) => Ok((name, text)),
            other => Err(GraphError::Answered(format!(
                "a vertex's {name} is {other}, where the codec writes text"
            ))),
        })
        .collect()
}

/// The annotation a vertex and the names of its tags are.
fn annotation(vertex: &Value, tags: &[String]) -> Result<Annotation, GraphError> {
    Ok(decode_annotation(&texts(vertex)?, tags)?)
}

/// The conversations a statement answers, each with when it began.
pub(crate) fn conversations_began(
    results: &[Value],
) -> Result<BTreeMap<ConversationId, String>, GraphError> {
    results
        .iter()
        .map(|vertex| Ok(decode_conversation(&texts(vertex)?)?))
        .collect()
}

/// The conversation a statement answers (`statements::conversation`).
pub(crate) fn conversation(projected: &Value) -> Result<GraphConversation, GraphError> {
    let Value::Array(turns) = field(projected, "turns")? else {
        return Err(GraphError::Answered(
            "a conversation's turns are no list".to_owned(),
        ));
    };
    let turns = turns.iter().map(|turn| {
        Ok(HeldTurn {
            turn_id: name(field(turn, "id")?)?,
            after: names(field(turn, "after")?)?,
            messages: names(field(turn, "messages")?)?,
        })
    });
    Ok(decode_held_conversation(
        &texts(field(projected, "c")?)?,
        turns.collect::<Result<_, GraphError>>()?,
        &names(field(projected, "given")?)?,
    )?)
}

/// A list of names.
fn names(listed: &Value) -> Result<Vec<String>, GraphError> {
    let Value::Array(items) = listed else {
        return Err(GraphError::Answered(format!(
            "a list of names was answered as {listed}"
        )));
    };
    items.iter().map(name).collect()
}

/// A name, or an id.
fn name(answered: &Value) -> Result<String, GraphError> {
    answered
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| GraphError::Answered(format!("a name was answered as {answered}")))
}

/// What a projection holds under `field`, which the statement names:
/// refused where it holds nothing there.
pub(crate) fn field<'r>(projected: &'r Value, field: &str) -> Result<&'r Value, GraphError> {
    projected
        .get(field)
        .ok_or_else(|| GraphError::Answered(format!("{projected} holds no `{field}`")))
}

/// The one result a statement answers: refused where it answers other than
/// one.
pub(crate) fn one(results: &[Value]) -> Result<&Value, GraphError> {
    match results {
        [result] => Ok(result),
        _ => Err(GraphError::Answered(format!(
            "a statement answered {} results, where it answers one",
            results.len()
        ))),
    }
}

/// The annotations a statement answers, each as its properties `a` and the
/// names of its `tags`.
pub(crate) fn annotations(results: &[Value]) -> Result<Vec<Annotation>, GraphError> {
    results
        .iter()
        .map(|projected| annotation(field(projected, "a")?, &names(field(projected, "tags")?)?))
        .collect()
}

/// The graph's indexes, as the management read answers them: as JSON text.
pub(crate) fn held_indexes(results: &[Value]) -> Result<Vec<Held>, GraphError> {
    let Value::String(text) = one(results)? else {
        return Err(GraphError::Answered(
            "the graph's indexes were answered as other than JSON text".to_owned(),
        ));
    };
    serde_json::from_str(text).map_err(|failed| {
        GraphError::Answered(format!(
            "the graph's indexes were answered as {text}: {failed}"
        ))
    })
}

/// A count.
pub(crate) fn count(counted: &Value) -> Result<u64, GraphError> {
    counted
        .as_u64()
        .ok_or_else(|| GraphError::Answered(format!("a count was answered as {counted}")))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{plain, properties, results};

    #[test]
    fn a_vertexs_properties_are_read_by_the_codecs_names() {
        assert_eq!(
            properties(&json!({"identifier": ["r1"], "archived": [false]})).expect("properties"),
            json!({"id": "r1", "archived": false})
                .as_object()
                .cloned()
                .expect("an object")
        );
        assert!(properties(&json!({"name": ["one", "two"]})).is_err());
    }

    #[test]
    fn a_value_map_is_read_as_a_map_of_lists() {
        let typed = json!({"@type": "g:Map", "@value": [
            "identifier", {"@type": "g:List", "@value": ["r1"]},
            "archived", {"@type": "g:List", "@value": [false]},
        ]});
        assert_eq!(
            plain(&typed).expect("plain"),
            json!({"identifier": ["r1"], "archived": [false]})
        );
    }

    #[test]
    fn an_empty_map_is_read_as_one_and_a_key_with_no_value_is_refused() {
        assert_eq!(
            plain(&json!({"@type": "g:Map", "@value": []})).expect("plain"),
            json!({})
        );
        assert!(plain(&json!({"@type": "g:Map", "@value": ["key"]})).is_err());
    }

    #[test]
    fn a_count_and_a_set_are_read_as_plain_values() {
        assert_eq!(
            plain(&json!({"@type": "g:Int64", "@value": 3})).expect("plain"),
            json!(3)
        );
        assert_eq!(
            plain(&json!({"@type": "g:Set", "@value": ["a", "b"]})).expect("plain"),
            json!(["a", "b"])
        );
        assert_eq!(
            plain(&json!({"@type": "g:Double", "@value": 1.5})).expect("plain"),
            json!(1.5)
        );
    }

    #[test]
    fn an_element_is_refused_by_its_type() {
        let vertex = json!({"@type": "g:Vertex", "@value": {"id": {"@type": "g:Int64", "@value": 4216}, "label": "Resource"}});
        assert_eq!(
            plain(&vertex).map_err(|refused| refused.to_string()),
            Err(
                "the server answered a g:Vertex, where a statement answers plain values".to_owned()
            )
        );
    }

    #[test]
    fn a_map_whose_key_is_not_text_is_refused() {
        let typed = json!({"@type": "g:Map", "@value": [{"@type": "g:T", "@value": "id"}, 1]});
        assert!(plain(&typed).is_err());
    }

    #[test]
    fn an_envelope_answers_its_results() {
        let envelope = json!({
            "requestId": "r",
            "status": {"message": "", "code": 200, "attributes": {"@type": "g:Map", "@value": []}},
            "result": {"data": {"@type": "g:List", "@value": [{"@type": "g:Int64", "@value": 1}]}, "meta": {"@type": "g:Map", "@value": []}},
        });
        assert_eq!(results(&envelope).expect("results"), vec![json!(1)]);
        assert!(results(&json!({"status": {}})).is_err());
    }
}
