//! What Protocol's `specs/src/worker/parser-cases.json` does not state of
//! reading a reply: what is blank, and what is logged of a reply. How each
//! span found is counted is `telemetry.rs`'s.

use serde_json::{Map, Value, json};
use xynolog::types::KbDid;
use xynolog_logging::testing::{logged_by, logging};
use xynolog_worker_jobs::parsers::{
    Anchored, read_assessments, read_comments, read_highlights, read_tags,
};

const TEXT: &str = "Ada met Babbage in London. London ignored them. Ada went home.";

/// Read, as a reply of each kind of detection in turn, an element that quotes
/// each of `quoted` and says what its kind requires of one.
fn read_as_each_kind(quoted: &[&str]) {
    let kb = KbDid::new("did:web:log.example").expect("a knowledge base's DID");
    let elements: Vec<Value> = quoted
        .iter()
        .map(|quoted| json!({ "exact": quoted, "comment": "Said.", "assessment": "Judged." }))
        .collect();
    read_highlights(&kb, &elements, TEXT);
    read_comments(&kb, &elements, TEXT);
    read_assessments(&kb, &elements, TEXT);
    read_tags(&kb, &elements, TEXT, "Place");
}

/// The lines `test` logged above `debug`, which says how much was read.
fn warned_by(test: &str) -> Vec<Value> {
    let above = |line: &Map<String, Value>| line["level"] != "debug";
    let lines = logged_by(test).into_iter().filter(above);
    lines.map(Value::Object).collect()
}

#[test]
fn logging_a_passage_the_text_does_not_have() {
    logging();
    read_as_each_kind(&["Lovelace was never here at all.", "Babbage"]);
}

#[test]
fn a_proposal_the_text_does_not_have_is_warned_of_by_its_motivation_and_a_tag_by_its_category_too()
{
    let unfound = |motivation: &str| {
        json!({
            "level": "warn", "message": "Proposal dropped — text not found in source",
            "motivation": motivation, "text": "Lovelace was never here at all.",
        })
    };
    let mut tag = unfound("tagging");
    tag["category"] = json!("Place");
    assert_eq!(
        warned_by("logging_a_passage_the_text_does_not_have"),
        [
            unfound("highlighting"),
            unfound("commenting"),
            unfound("assessing"),
            tag,
        ]
    );
}

#[test]
fn logging_a_passage_quoted_in_other_letters() {
    logging();
    read_as_each_kind(&["babbage"]);
}

#[test]
fn a_passage_found_where_the_model_did_not_say_which_is_warned_of_in_the_words_the_model_quoted() {
    let doubtful = |label: &str| {
        json!({
            "level": "warn", "message": "Annotation anchored via degraded method",
            "label": label, "text": "babbage", "anchorMethod": "fuzzy-match",
        })
    };
    assert_eq!(
        warned_by("logging_a_passage_quoted_in_other_letters"),
        ["highlight", "comment", "assessment", "tag"].map(doubtful)
    );
}

#[test]
fn logging_a_reply_some_of_which_proposes_nothing() {
    logging();
    let kb = KbDid::new("did:web:log.example").expect("a knowledge base's DID");
    let elements = [
        json!({ "exact": "Babbage", "comment": "Said." }),
        json!({ "exact": "Ada met" }),
        Value::Null,
        json!(7),
    ];
    read_comments(&kb, &elements, TEXT);
    read_tags(&kb, &elements, TEXT, "Place");
}

#[test]
fn a_commenting_and_a_tagging_reply_say_how_many_of_their_elements_were_proposals() {
    let read = |motivation: &str, proposals: &str| {
        json!({
            "level": "debug", "message": "Read the proposals of a reply",
            "motivation": motivation, "proposals": proposals, "elements": "4",
        })
    };
    let lines = logged_by("logging_a_reply_some_of_which_proposes_nothing");
    assert_eq!(
        lines.into_iter().map(Value::Object).collect::<Vec<_>>(),
        [read("commenting", "1"), read("tagging", "2")]
    );
}

#[test]
fn logging_a_reply_that_is_read_whole() {
    logging();
    read_as_each_kind(&["Babbage"]);
}

#[test]
fn a_reply_whose_every_passage_is_found_in_one_place_is_warned_of_by_nothing() {
    assert_eq!(
        warned_by("logging_a_reply_that_is_read_whole"),
        [] as [Value; 0]
    );
}

#[test]
fn blank_is_no_characters_or_white_space_only_as_the_tables_count_white_space() {
    fn proposals<Match>(read: Anchored<Match>) -> u64 {
        read.matches.len() as u64 + read.dropped
    }
    let kb = KbDid::new("did:web:blank.example").expect("a knowledge base's DID");
    let of_both = |said: &str| {
        let element = |member: &str| -> [Value; 1] { [json!({"exact": "Babbage", member: said})] };
        [
            proposals(read_comments(&kb, &element("comment"), TEXT)),
            proposals(read_assessments(&kb, &element("assessment"), TEXT)),
        ]
    };

    // The next-line character has the White_Space property. The information separators do not, though Python strips them,
    // and neither does the byte order mark, though JavaScript trims it.
    for blank in ["", " ", "\t\n", "\u{85}", "\u{2003}\u{a0}"] {
        assert_eq!(of_both(blank), [0, 0], "{blank:?}");
    }
    for something in ["x", " x ", "\u{1c}", "\u{1f}", "\u{feff}"] {
        assert_eq!(of_both(something), [1, 1], "{something:?}");
    }
}
