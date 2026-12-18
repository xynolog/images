//! The schema's names, held to Protocol's `specs/src/graph/schema.json`:
//! each kind of node's label, key and lookups, each kind of relationship's
//! type and the kinds of node it joins, and the stub. A node with a row
//! holds what its codec writes, so its key and every lookup is a property
//! this crate's codec writes of it, as the codec table's first stored case
//! of that row has it.
//!
//! Every member of the table is named, with no `..`: a schema that grows a
//! kind of node, a kind of relationship or a member of one fails to compile
//! here.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use xynolog::protocol_data::{GraphCodecCasesResourceStored, graph_codec_cases, graph_schema};
use xynolog::read_as;
use xynolog::types::{
    Annotation, GraphSchema, GraphSchemaNodes, GraphSchemaNodesResource as NodeStated,
    GraphSchemaRelationships, GraphSchemaRelationshipsBelongsTo as RelationshipStated,
    GraphSchemaStub, ResourceDescriptor,
};
use xynolog_graph::codec::{encode_annotation, encode_resource};
use xynolog_graph::schema::{
    ANNOTATION, BELONGS_TO, ENTITY_TYPE, NodeKind, REFERENCES, RESOURCE, RelationshipKind, STUB,
    TAGGED_AS,
};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// The kind of node the table names under `nodes`.
fn kind_named(name: &str) -> NodeKind {
    match name {
        "resource" => RESOURCE,
        "annotation" => ANNOTATION,
        "entityType" => ENTITY_TYPE,
        other => panic!("the schema names a kind of node it has no member for: {other}"),
    }
}

/// The properties this crate's codec writes of the codec table's first
/// stored case of a row.
fn written_of(row: &str) -> BTreeSet<String> {
    let table = graph_codec_cases(&protocol()).expect("the codec table reads as its type");
    let mut cases = table.cases.into_iter();
    match row {
        "annotationStored" => {
            let stored = cases
                .find_map(|case| case.annotation_stored)
                .expect("the codec table stores an annotation");
            let annotation: Annotation =
                read_as(stored.annotation).expect("the table's annotation is an annotation");
            encode_annotation(&annotation)
                .expect("the codec stores the table's annotation")
                .into_keys()
                .collect()
        }
        "resourceStored" => {
            let stored = cases
                .find_map(|case| match case.resource_stored {
                    Some(GraphCodecCasesResourceStored::Stored(stored)) => Some(stored),
                    _ => None,
                })
                .expect("the codec table stores a resource");
            let resource: ResourceDescriptor =
                read_as(stored.resource).expect("the table's resource is a resource");
            encode_resource(&resource)
                .expect("the codec stores the table's resource")
                .into_iter()
                .map(|(property, _)| property)
                .collect()
        }
        other => {
            panic!("a node's row names a part of the codec table no codec here writes: {other}")
        }
    }
}

fn holds_node(name: &str, stated: NodeStated, kind: NodeKind) {
    let NodeStated {
        label,
        row,
        key,
        lookups,
    } = stated;
    assert_eq!(label, kind.label, "{name}'s label");
    assert_eq!(key, kind.key, "{name}'s key");
    assert_eq!(lookups, kind.lookups, "{name}'s lookups");
    // A node without a row holds its key alone, which its label and key above state.
    if let Some(row) = row {
        let written = written_of(&row);
        for property in std::iter::once(kind.key).chain(kind.lookups.iter().copied()) {
            assert!(
                written.contains(property),
                "{name} is found by {property}, which its codec does not write"
            );
        }
    }
}

fn holds_relationship(name: &str, stated: RelationshipStated, kind: RelationshipKind) {
    // What one says is the table's prose, and no name.
    let RelationshipStated {
        r#type,
        from,
        to,
        says: _,
    } = stated;
    assert_eq!(r#type, kind.r#type, "{name}'s type");
    assert_eq!(kind_named(&from), kind.from, "{name} goes from {from}");
    assert_eq!(kind_named(&to), kind.to, "{name} goes to {to}");
}

#[test]
fn every_name_of_the_schema_is_the_one_the_table_states() {
    let GraphSchema {
        _comment,
        nodes,
        relationships,
        stub,
    } = graph_schema(&protocol()).expect("the schema table reads as its type");
    let GraphSchemaNodes {
        resource,
        annotation,
        entity_type,
    } = nodes;
    holds_node("resource", resource, RESOURCE);
    holds_node("annotation", annotation, ANNOTATION);
    holds_node("entityType", entity_type, ENTITY_TYPE);
    let GraphSchemaRelationships {
        belongs_to,
        references,
        tagged_as,
    } = relationships;
    holds_relationship("belongsTo", belongs_to, BELONGS_TO);
    holds_relationship("references", references, REFERENCES);
    holds_relationship("taggedAs", tagged_as, TAGGED_AS);
    let GraphSchemaStub { node, marker } = stub;
    assert_eq!(kind_named(&node), STUB.node, "a stub is a {node}");
    assert_eq!(marker, STUB.marker, "what marks a stub");
}
