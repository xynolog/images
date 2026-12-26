//! What a store finds of a conversation, read back: its node, its turns and
//! the texts a model was given in it. A store that writes each of them whole
//! holds none that is refused here; one that lost an edge does.

use std::collections::{BTreeMap, BTreeSet};

use xynolog::types::{ResourceId, TurnId};
use xynolog_graph::codec::{HeldTurn, decode_held_conversation};
use xynolog_graph::store::{GraphConversation, GraphTurn};

const BEGAN: &str = "2020-03-04T05:06:01.000Z";

fn node(properties: &[(&str, &str)]) -> BTreeMap<String, String> {
    properties
        .iter()
        .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
        .collect()
}

fn texts(listed: &[&str]) -> Vec<String> {
    listed.iter().map(|text| (*text).to_owned()).collect()
}

fn turn(turn_id: &str, after: &[&str], messages: &[&str]) -> HeldTurn {
    HeldTurn {
        turn_id: turn_id.to_owned(),
        after: texts(after),
        messages: texts(messages),
    }
}

fn turn_id(id: &str) -> TurnId {
    TurnId::new(id).expect("an id")
}

fn resource_id(id: &str) -> ResourceId {
    ResourceId::new(id).expect("an id")
}

#[test]
fn a_conversation_is_read_back_with_what_each_turn_comes_after_and_its_message() {
    let held = decode_held_conversation(
        &node(&[("id", "c-1"), ("created", BEGAN)]),
        vec![
            turn("t-2", &["t-1"], &["res-2"]),
            turn("t-1", &[], &["res-1"]),
        ],
        &texts(&["res-text"]),
    );
    assert_eq!(
        held,
        Ok(GraphConversation {
            created: BEGAN.to_owned(),
            turns: BTreeMap::from([
                (
                    turn_id("t-1"),
                    GraphTurn {
                        prior_turn_id: None,
                        resource_id: resource_id("res-1"),
                    }
                ),
                (
                    turn_id("t-2"),
                    GraphTurn {
                        prior_turn_id: Some(turn_id("t-1")),
                        resource_id: resource_id("res-2"),
                    }
                ),
            ]),
            given: BTreeSet::from([resource_id("res-text")]),
        })
    );
}

#[test]
fn a_conversation_with_a_turn_of_another_shape_is_refused() {
    for (held, said) in [
        (
            turn("t-1", &[], &[]),
            "its turn t-1 comes after 0 turns and has 0 messages",
        ),
        (
            turn("t-1", &[], &["res-1", "res-2"]),
            "its turn t-1 comes after 0 turns and has 2 messages",
        ),
        (
            turn("t-3", &["t-1", "t-2"], &["res-3"]),
            "its turn t-3 comes after 2 turns and has 1 messages",
        ),
    ] {
        let refused =
            decode_held_conversation(&node(&[("id", "c-1"), ("created", BEGAN)]), vec![held], &[])
                .expect_err("a turn of no such shape");
        assert_eq!(
            refused.to_string(),
            format!("Conversation c-1 is not one the protocol states: {said}")
        );
    }
}

#[test]
fn a_conversations_node_that_lacks_a_property_is_refused_by_its_name() {
    for (properties, said) in [
        (
            node(&[("id", "c-1")]),
            "Conversation c-1 missing required field: created",
        ),
        (
            node(&[("created", BEGAN)]),
            "Conversation missing required field: id",
        ),
    ] {
        let refused = decode_held_conversation(&properties, Vec::new(), &[])
            .expect_err("a node that lacks a property");
        assert_eq!(refused.to_string(), said);
    }
}
