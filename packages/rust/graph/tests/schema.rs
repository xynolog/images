//! A node with a row holds what its codec writes, so its key and every
//! lookup is a property this crate's codec writes of it, as the codec
//! table's first stored case of that row has it. A store that keeps a key
//! unique, or indexes a lookup, keeps it on a property it is given.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use xynolog::protocol_data::{GraphCodecCasesResourceStored, graph_codec_cases};
use xynolog::read_as;
use xynolog::types::{
    Annotation, ConversationId, GraphSchemaNodesResource, ResourceDescriptor, TurnId,
};
use xynolog_graph::codec::{encode_annotation, encode_conversation, encode_resource, encode_turn};
use xynolog_graph::schema::nodes;

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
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
        "conversationStored" => {
            let stored = cases
                .find_map(|case| case.conversation_stored)
                .expect("the codec table stores a conversation");
            let id = ConversationId::new(stored.conversation_id).expect("the table's id is one");
            encode_conversation(&id, &stored.began)
                .into_keys()
                .collect()
        }
        "turnStored" => {
            let stored = cases
                .find_map(|case| case.turn_stored)
                .expect("the codec table stores a turn");
            let conversation_id =
                ConversationId::new(stored.conversation_id).expect("the table's id is one");
            let turn_id = TurnId::new(stored.turn_id).expect("the table's id is one");
            encode_turn(&conversation_id, &turn_id)
                .into_keys()
                .collect()
        }
        other => {
            panic!("a node's row names a part of the codec table no codec here writes: {other}")
        }
    }
}

#[test]
fn every_node_is_found_by_properties_its_codec_writes() {
    for GraphSchemaNodesResource {
        label,
        row,
        key,
        lookups,
    } in nodes()
    {
        // A node without a row holds its key alone, which a store writes as
        // the schema names it.
        let Some(row) = row else { continue };
        let written = written_of(row);
        for property in std::iter::once(key).chain(lookups) {
            assert!(
                written.contains(property),
                "{label} is found by {property}, which its codec does not write"
            );
        }
    }
}
