//! What Protocol's `specs/src/worker/parser-cases.json` does not state of
//! reading a reply. How each span found is counted is `telemetry.rs`'s.

use serde_json::{Value, json};
use xynolog::types::KbDid;
use xynolog_worker_jobs::parsers::{Anchored, read_assessments, read_comments};

const TEXT: &str = "Ada met Babbage in London. London ignored them. Ada went home.";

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
