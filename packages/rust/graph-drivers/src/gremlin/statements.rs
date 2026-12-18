//! Each statement a Gremlin store sends, once: a function of typed values
//! that answers the script, every value written into it by `literal`. A
//! statement is made nowhere else, so the connection sends nothing of its
//! own.
//!
//! Each answers plain values, a vertex as its `valueMap()` and a write as
//! nothing or a count, never an element (`answers`).

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use xynolog::types::{AnnotationId, ResourceId};
use xynolog_graph::store::ResourceChange;

use super::literal::{boolean, string};
use super::spelled;

/// A script, and the language it is written in.
pub(crate) struct Statement {
    language: &'static str,
    script: String,
}

impl Statement {
    pub(crate) fn language(&self) -> &'static str {
        self.language
    }

    pub(crate) fn script(&self) -> &str {
        &self.script
    }
}

/// `script`, in `gremlin-lang`: the grammar Neptune takes, and JanusGraph
/// takes when a request names it.
fn traversal(script: String) -> Statement {
    Statement {
        language: "gremlin-lang",
        script,
    }
}

/// A property's value, as a literal: text and a boolean as themselves, and
/// anything else, such as a list, as its JSON text, which is how a Gremlin
/// store keeps one.
fn value(held: &Value) -> String {
    match held {
        Value::String(text) => string(text),
        Value::Bool(flag) => boolean(*flag).to_owned(),
        other => string(&other.to_string()),
    }
}

/// The steps that set each property of a row, each `single`.
fn setting<'r>(row: impl IntoIterator<Item = (&'r str, String)>) -> String {
    row.into_iter()
        .map(|(name, written)| format!(".property(single,{},{written})", string(spelled(name))))
        .collect()
}

/// The vertex of `label` whose `key` holds `held`.
fn keyed(label: &str, key: &str, held: &str) -> String {
    format!(
        "has({},{},{})",
        string(label),
        string(spelled(key)),
        string(held)
    )
}

/// A resource's vertex, by its id.
fn resource_vertex(resource_id: &ResourceId) -> String {
    format!("g.V().{}", keyed("Resource", "id", resource_id.as_str()))
}

/// An annotation's vertex, by its id.
fn annotation_vertex(annotation_id: &AnnotationId) -> String {
    format!(
        "g.V().{}",
        keyed("Annotation", "id", annotation_id.as_str())
    )
}

/// An answer of the server, which changes nothing there.
pub(crate) fn reached() -> Statement {
    traversal("g.inject(0)".to_owned())
}

/// A resource's vertex, made of its row.
pub(crate) fn resource_added(row: &Map<String, Value>) -> Statement {
    traversal(format!(
        "g.addV('Resource'){}.iterate()",
        setting(row.iter().map(|(name, held)| (name.as_str(), value(held))))
    ))
}

/// A resource's properties.
pub(crate) fn resource(resource_id: &ResourceId) -> Statement {
    traversal(format!("{}.valueMap()", resource_vertex(resource_id)))
}

/// What a change sets on a resource.
pub(crate) fn resource_changed(resource_id: &ResourceId, change: &ResourceChange) -> Statement {
    let archived = change
        .archived
        .map(|archived| ("archived", boolean(archived).to_owned()));
    let entity_types = change
        .entity_types
        .as_ref()
        .map(|entity_types| ("entityTypes", value(&Value::from(entity_types.clone()))));
    traversal(format!(
        "{}{}.iterate()",
        resource_vertex(resource_id),
        setting(archived.into_iter().chain(entity_types))
    ))
}

/// A resource's vertex, gone.
pub(crate) fn resource_dropped(resource_id: &ResourceId) -> Statement {
    traversal(format!("{}.drop().iterate()", resource_vertex(resource_id)))
}

/// Every resource's properties.
pub(crate) fn resources() -> Statement {
    traversal("g.V().hasLabel('Resource').valueMap()".to_owned())
}

/// An annotation's vertex, made of its row.
pub(crate) fn annotation_added(row: &BTreeMap<String, String>) -> Statement {
    traversal(format!(
        "g.addV('Annotation'){}.iterate()",
        setting(row.iter().map(|(name, text)| (name.as_str(), string(text))))
    ))
}

/// An edge of `label` from an annotation to a resource.
pub(crate) fn edge_added(
    annotation_id: &AnnotationId,
    label: &str,
    resource_id: &ResourceId,
) -> Statement {
    traversal(format!(
        "{}.addE({}).to(__.V().{}).count()",
        annotation_vertex(annotation_id),
        string(label),
        keyed("Resource", "id", resource_id.as_str())
    ))
}

/// How many entity types of a name the graph holds.
pub(crate) fn entity_types_named(name: &str) -> Statement {
    traversal(format!(
        "g.V().{}.count()",
        keyed("EntityType", "name", name)
    ))
}

/// An entity type's vertex, of its name.
pub(crate) fn entity_type_added(name: &str) -> Statement {
    traversal(format!(
        "g.addV('EntityType'){}.iterate()",
        setting([("name", string(name))])
    ))
}

/// A tag edge from an annotation to the entity type of a name.
pub(crate) fn tag_added(annotation_id: &AnnotationId, name: &str) -> Statement {
    traversal(format!(
        "{}.addE('TAGGED_AS').to(__.V().{}).count()",
        annotation_vertex(annotation_id),
        keyed("EntityType", "name", name)
    ))
}

/// The names an annotation's tag edges lead to.
pub(crate) fn tags(annotation_id: &AnnotationId) -> Statement {
    traversal(format!(
        "{}.out('TAGGED_AS').has('EntityType').values('name')",
        annotation_vertex(annotation_id)
    ))
}

/// An annotation's properties.
pub(crate) fn annotation(annotation_id: &AnnotationId) -> Statement {
    traversal(format!("{}.valueMap()", annotation_vertex(annotation_id)))
}

/// An annotation's vertex, its properties made its row.
pub(crate) fn annotation_rewritten(
    annotation_id: &AnnotationId,
    row: &BTreeMap<String, String>,
) -> Statement {
    traversal(format!(
        "{}.sideEffect(__.properties().drop()){}.iterate()",
        annotation_vertex(annotation_id),
        setting(row.iter().map(|(name, text)| (name.as_str(), string(text))))
    ))
}

/// An annotation's edges of `label`, gone.
pub(crate) fn edges_dropped(annotation_id: &AnnotationId, label: &str) -> Statement {
    traversal(format!(
        "{}.outE({}).drop().iterate()",
        annotation_vertex(annotation_id),
        string(label)
    ))
}

/// An annotation's vertex, gone.
pub(crate) fn annotation_dropped(annotation_id: &AnnotationId) -> Statement {
    traversal(format!(
        "{}.drop().iterate()",
        annotation_vertex(annotation_id)
    ))
}

/// The properties of each annotation whose `property` holds a resource's id.
pub(crate) fn annotations_by(property: &str, resource_id: &ResourceId) -> Statement {
    traversal(format!(
        "g.V().hasLabel('Annotation').has({},{}).valueMap()",
        string(spelled(property)),
        string(resource_id.as_str())
    ))
}

/// Every vertex, gone.
pub(crate) fn cleared() -> Statement {
    traversal("g.V().drop().iterate()".to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value, json};
    use xynolog::types::ResourceId;

    use super::{resource, resource_added};

    #[test]
    fn a_resource_is_found_by_its_key_under_the_name_it_is_kept_as() {
        let resource_id = ResourceId::new("res-1").expect("an id");
        assert_eq!(
            resource(&resource_id).script(),
            "g.V().has('Resource','identifier','res-1').valueMap()"
        );
    }

    #[test]
    fn a_row_is_set_single_with_a_list_as_its_json_text() {
        let Value::Object(row) = json!({"id": "r1", "archived": false, "entityTypes": ["Place"]})
        else {
            unreachable!()
        };
        let row: Map<String, Value> = row;
        assert_eq!(
            resource_added(&row).script(),
            r#"g.addV('Resource').property(single,'archived',false).property(single,'entityTypes','["Place"]').property(single,'identifier','r1').iterate()"#
        );
    }
}
