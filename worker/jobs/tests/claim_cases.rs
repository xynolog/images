//! Finding a claim again in a PDF's text, held to the `claims` and the
//! `landing` of Protocol's `specs/src/annotations/pdf-locate-cases.json`: every
//! place the text has a claim, and which of them a citation is anchored to, by
//! where the compiler said it ended. The table's `cases` are the locating
//! every SDK does for a span of a PDF, and each SDK runs them.

use std::ops::Range;
use std::path::Path;

use xynolog::protocol_data::annotations_pdf_locate_cases;
use xynolog::types::{AnchoredText, PdfTextItem};
use xynolog_worker_jobs::claim_search::{find_claim_spans, find_landed_claim};
use xynolog_worker_typst::Landed;

fn offset(stated: i64) -> u64 {
    u64::try_from(stated).expect("the table states an offset or a page")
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

#[test]
fn a_citation_is_anchored_to_the_place_it_landed_or_to_none() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let landings = annotations_pdf_locate_cases(&protocol)
        .expect("the table is read as its type")
        .landing;
    assert!(
        landings.len() >= 13,
        "the table has fewer landings than it did: a gate that runs less passes on silence"
    );
    // Both answers are held: at a place, and at none.
    assert!(landings.iter().any(|case| case.span.is_some()));
    assert!(landings.iter().any(|case| case.span.is_none()));

    for case in landings {
        let items = case
            .items
            .into_iter()
            .map(|item| serde_json::from_value::<PdfTextItem>(item).expect("an item of a text"))
            .collect();
        let anchored = AnchoredText {
            text: case.text,
            items,
        };
        let landed = Landed {
            page: offset(case.landed.page),
            x: case.landed.x,
            y: case.landed.y,
        };
        let stated = case.span.map(|span| offset(span.start)..offset(span.end));
        assert_eq!(
            find_landed_claim(&anchored, &case.claim, &landed),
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
