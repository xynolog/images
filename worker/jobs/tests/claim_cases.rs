//! Finding a claim again in a PDF's text, held to the `claims` of Protocol's
//! `specs/src/annotations/pdf-locate-cases.json`. The table's `cases` are the
//! locating every SDK does for a span of a PDF, and each SDK runs them.

use std::ops::Range;
use std::path::Path;

use xynolog::protocol_data::annotations_pdf_locate_cases;
use xynolog_worker_jobs::claim_search::find_claim_spans;

fn offset(stated: i64) -> u64 {
    u64::try_from(stated).expect("the table states an offset")
}

#[test]
fn a_claim_is_found_at_every_place_the_table_says() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let claims = annotations_pdf_locate_cases(&protocol)
        .expect("the table is read as its type")
        .claims;
    assert!(
        claims.len() >= 21,
        "the table has fewer claims than it did: a gate that runs less passes on silence"
    );
    // Every answer is held: no place, one place, several.
    assert!(claims.iter().any(|case| case.spans.is_empty()));
    assert!(claims.iter().any(|case| case.spans.len() == 1));
    assert!(claims.iter().any(|case| case.spans.len() > 1));

    for case in &claims {
        let stated: Vec<Range<u64>> = case
            .spans
            .iter()
            .map(|span| offset(span.start)..offset(span.end))
            .collect();
        assert_eq!(
            find_claim_spans(&case.text, &case.claim),
            stated,
            "{}",
            case.why
        );
    }
}

/// Where each place `claim` has in `text` starts and ends.
fn places(text: &str, claim: &str) -> Vec<(u64, u64)> {
    find_claim_spans(text, claim)
        .into_iter()
        .map(|place| (place.start, place.end))
        .collect()
}

#[test]
fn a_break_is_passed_over_with_one_space_beside_it_at_the_most() {
    // One space before the break and one after it are the break's own. A second on either side is a space the claim
    // does not have.
    assert_eq!(places("extraor \n dinarily", "extraordinarily"), [(0, 18)]);
    assert_eq!(places("extraor  \ndinarily", "extraordinarily"), []);
    assert_eq!(places("extraor\n  dinarily", "extraordinarily"), []);
}

#[test]
fn a_space_is_never_passed_over_for_nothing() {
    assert_eq!(places("a b c", "abc"), []);
    assert_eq!(places("a\nb\nc", "abc"), [(0, 5)]);
}
