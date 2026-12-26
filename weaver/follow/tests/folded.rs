//! Which logs of the record the Weaver follows and which events its fold
//! applies, held to Protocol's `specs/src/weaver/folded.json`.
//!
//! Each event the table lists is one the fold applies, by its name, and each
//! event of the record it does not list is one the fold takes as nothing:
//! it leaves the graph as it is. What the fold does with each one it applies
//! is held by `fold_cases.rs`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::json;
use xynolog::channels::PERSISTED_EVENT_TYPES;
use xynolog::protocol_data::weaver_folded;
use xynolog::read_as;
use xynolog::types::{StoredEventResponse, WeaverFoldedFollowsItem};
use xynolog_core::streams::StreamKind;
use xynolog_weaver_follow::fold::{Become, Fold, fold};
use xynolog_weaver_follow::folded::{FOLLOWS, Folded};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

#[test]
fn the_weaver_follows_the_logs_the_table_says() {
    let table =
        weaver_folded(&protocol()).expect("the table of the events folded is read as its type");
    let follows: Vec<StreamKind> = table
        .follows
        .iter()
        .map(|kind| match kind {
            WeaverFoldedFollowsItem::Resource => StreamKind::Resource,
            WeaverFoldedFollowsItem::Vocabulary => StreamKind::Vocabulary,
            WeaverFoldedFollowsItem::Principal => StreamKind::Principal,
            WeaverFoldedFollowsItem::Conversation => StreamKind::Conversation,
        })
        .collect();
    assert_eq!(follows, FOLLOWS);
}

#[test]
fn the_fold_applies_each_event_the_table_lists_and_takes_every_other_event_of_the_record_as_nothing()
 {
    let table =
        weaver_folded(&protocol()).expect("the table of the events folded is read as its type");
    assert!(
        !table.events.is_empty(),
        "the table of the events folded lists none: a gate that runs nothing passes on silence"
    );
    let listed: BTreeSet<&str> = table.events.iter().map(String::as_str).collect();
    assert_eq!(
        listed.len(),
        table.events.len(),
        "the table lists an event twice"
    );
    for event in &listed {
        assert!(
            PERSISTED_EVENT_TYPES.contains(event),
            "the table lists {event}, which is no event of the record"
        );
        let folded = Folded::of(event).unwrap_or_else(|| {
            panic!("the Weaver takes {event} as nothing, and the table says its fold applies it")
        });
        assert_eq!(
            folded.name(),
            *event,
            "the Weaver folds {event} by another name"
        );
    }
    for event in PERSISTED_EVENT_TYPES {
        if !listed.contains(event) {
            assert_eq!(
                Folded::of(event),
                None,
                "the Weaver folds {event}, and the table says it takes it as nothing"
            );
        }
    }
    let folded: BTreeSet<&str> = Folded::EVERY.iter().map(|folded| folded.name()).collect();
    assert_eq!(
        folded, listed,
        "what the Weaver folds is not what the table lists"
    );
    assert_eq!(
        folded.len(),
        Folded::EVERY.len(),
        "the Weaver folds an event twice"
    );
}

#[test]
fn an_event_of_the_record_the_fold_has_no_use_for_leaves_the_graph_as_it_is() {
    let mut unfolded = 0;
    for event_type in PERSISTED_EVENT_TYPES {
        if Folded::of(event_type).is_some() {
            continue;
        }
        unfolded += 1;
        let event: StoredEventResponse = read_as(json!({
            "id": "evt-1",
            "type": event_type,
            "timestamp": "2020-03-04T05:06:07.000Z",
            "userId": "did:web:example.org:users:ada",
            "resourceId": "res-1",
            "version": 1,
            "payload": {},
            "metadata": {"sequenceNumber": 1},
        }))
        .expect("an event of the record with an empty payload is a stored event");
        assert_eq!(fold(&event), Ok(Fold::Now(Become::AsItIs)), "{event_type}");
    }
    assert!(
        unfolded > 0,
        "the fold applies every event of the record: this test holds nothing"
    );
}
