//! Which events of the record the Smelter applies, held to Protocol's
//! `specs/src/smelter/applied.json`.
//!
//! Each event the table lists is one the Smelter applies, by its name, and
//! each event of the record it does not list is one the Smelter takes as
//! nothing. What applying each one does is held by the Smelter's own tests.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use xynolog::channels::PERSISTED_EVENT_TYPES;
use xynolog::protocol_data::smelter_applied;
use xynolog_smelter_follow::applied::Applied;

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

#[test]
fn the_smelter_applies_each_event_the_table_lists_and_takes_every_other_event_of_the_record_as_nothing()
 {
    let table =
        smelter_applied(&protocol()).expect("the table of the events applied is read as its type");
    assert!(
        !table.events.is_empty(),
        "the table of the events applied lists none: a gate that runs nothing passes on silence"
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
        let applied = Applied::of(event).unwrap_or_else(|| {
            panic!("the Smelter takes {event} as nothing, and the table says it applies it")
        });
        assert_eq!(
            applied.name(),
            *event,
            "the Smelter applies {event} by another name"
        );
    }
    for event in PERSISTED_EVENT_TYPES {
        if !listed.contains(event) {
            assert_eq!(
                Applied::of(event),
                None,
                "the Smelter applies {event}, and the table says it takes it as nothing"
            );
        }
    }
    let applied: BTreeSet<&str> = Applied::EVERY
        .iter()
        .map(|applied| applied.name())
        .collect();
    assert_eq!(
        applied, listed,
        "what the Smelter applies is not what the table lists"
    );
    assert_eq!(
        applied.len(),
        Applied::EVERY.len(),
        "the Smelter applies an event twice"
    );
}
