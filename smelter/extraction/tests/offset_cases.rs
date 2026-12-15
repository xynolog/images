//! Runs every case of protocol/specs/src/text/offset-cases.json through the
//! crate's offsets, both ways the table says: a span found by the string's own
//! search is counted as the Smelter counts what comes before a word, and a
//! span given as offsets is read back as the Smelter reads a word's text.

use std::path::Path;
use xynolog::protocol_data::text_offset_cases;
use xynolog_smelter_extraction::offsets::{Offsets, code_points};

/// A count the table states, as the count it is.
fn count(stated: i64) -> u64 {
    u64::try_from(stated).unwrap_or_else(|_| panic!("{stated} is no count"))
}

#[test]
fn every_span_of_the_offset_table_is_counted_and_read_back_in_code_points() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let table = text_offset_cases(&protocol).expect("the offset table is read as its type");
    assert!(
        !table.cases.is_empty(),
        "the offset table has no cases: a gate that runs nothing passes on silence"
    );
    for case in &table.cases {
        let why = &case.why;
        let text = case.text.as_str();
        assert_eq!(code_points(text), count(case.code_points), "{why}");
        let offsets = Offsets::of(text);
        for span in &case.spans {
            let exact = span.exact.as_str();
            let (start, end) = (count(span.start), count(span.end));
            let earlier = usize::try_from(span.occurrence - 1)
                .unwrap_or_else(|_| panic!("{why}: {} is no occurrence", span.occurrence));
            let (index, _) = text
                .match_indices(exact)
                .nth(earlier)
                .unwrap_or_else(|| panic!("{why}: the text has no such {exact}"));
            assert_eq!(
                (
                    code_points(&text[..index]),
                    code_points(&text[..index + exact.len()])
                ),
                (start, end),
                "{why}: where {exact} was found"
            );
            assert_eq!(
                offsets.between(start, end),
                Some(exact),
                "{why}: what is at {exact}'s offsets"
            );
        }
    }
}
