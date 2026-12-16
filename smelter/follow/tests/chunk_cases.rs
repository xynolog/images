//! How a text is cut into the chunks that are embedded, held to Protocol's
//! `specs/src/text/chunk-cases.json`.
//!
//! It is the table every cutter of a text runs, the Worker's and the
//! Smelter's, so that a text is cut the same way whoever cuts it. Some of
//! its texts have characters outside ASCII and outside the Basic
//! Multilingual Plane: every offset and length counts code points.

use std::path::{Path, PathBuf};

use xynolog::protocol_data::{
    TextChunkCasesChunking, TextChunkCasesSmelterChunking, text_chunk_cases,
};
use xynolog_smelter_follow::chunking::{Chunking, Cut, chunk_text, cut_chunk, estimate_tokens};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

/// A number of the table, as the count it is: `None` for one under 0, which
/// no count is.
fn count(stated: i64) -> Option<u64> {
    u64::try_from(stated).ok()
}

/// A chunking as the table states one: `None` where it is refused, by the
/// count it is stated in or when it is made.
fn chunking_of(chunk_size: i64, overlap: i64) -> Option<Chunking> {
    Chunking::new(count(chunk_size)?, count(overlap)?).ok()
}

fn offset(stated: i64, why: &str) -> usize {
    usize::try_from(stated).unwrap_or_else(|_| panic!("{why}: {stated} is no offset"))
}

#[test]
fn the_table_s_defaults_are_a_chunking_that_is_made() {
    let table = text_chunk_cases(&protocol()).expect("the chunk table is read as its type");
    let TextChunkCasesSmelterChunking {
        chunk_size,
        overlap,
    } = table.defaults;
    assert!(
        chunking_of(chunk_size, overlap).is_some(),
        "the table's defaults are refused"
    );
}

#[test]
fn a_chunking_outside_its_bounds_is_refused_when_it_is_made() {
    let table = text_chunk_cases(&protocol()).expect("the chunk table is read as its type");
    assert!(
        table.refused.len() >= 3,
        "the chunk table refuses fewer chunkings than it did"
    );
    for refused in &table.refused {
        let TextChunkCasesChunking {
            chunk_size,
            overlap,
        } = refused.chunking;
        assert!(
            chunking_of(chunk_size, overlap).is_none(),
            "{}: the chunking is made",
            refused.why
        );
    }
}

#[test]
fn each_text_is_estimated_cut_whole_and_cut_at_each_offset_as_the_table_says() {
    let table = text_chunk_cases(&protocol()).expect("the chunk table is read as its type");
    assert!(
        table.cases.len() >= 20,
        "the chunk table has fewer cases than it did: a gate that runs less passes on silence"
    );
    for case in &table.cases {
        let why = &case.why;
        let chunking = chunking_of(case.chunking.chunk_size, case.chunking.overlap)
            .unwrap_or_else(|| panic!("{why}: the case's chunking is refused"));
        assert_eq!(
            estimate_tokens(&case.text),
            offset(case.estimated_tokens, why),
            "{why}: the estimate"
        );
        assert_eq!(
            chunk_text(&case.text, &chunking),
            case.chunks,
            "{why}: the chunks"
        );
        for stated in &case.cuts {
            let at = offset(stated.at, why);
            let cut = cut_chunk(&case.text, at, &chunking)
                .unwrap_or_else(|refused| panic!("{why}: the cut at {at} is refused: {refused}"));
            assert_eq!(
                cut,
                Cut {
                    piece: stated.piece.clone(),
                    next: offset(stated.next, why),
                },
                "{why}: the cut at {at}"
            );
        }
    }
}

// The table holds every cut of a walk. These hold the two ends of what `at`
// may be.

fn five_and_one() -> Chunking {
    Chunking::new(5, 1).expect("a chunking of 5 and 1 is made")
}

#[test]
fn a_cut_at_the_end_of_the_text_takes_nothing_and_stays_there() {
    // Three code points, the last two outside the basic plane.
    assert_eq!(
        cut_chunk("a😀😀", 3, &five_and_one()),
        Ok(Cut {
            piece: String::new(),
            next: 3,
        })
    );
}

#[test]
fn an_at_the_text_does_not_have_is_refused() {
    // Four is past the end of three code points, though not of the string's
    // nine bytes. An offset under 0 is no `usize`.
    let refused = cut_chunk("a😀😀", 4, &five_and_one()).expect_err("4 is no offset of the text");
    assert_eq!(
        refused.to_string(),
        "offset 4 is not in a text of 3 code points"
    );
}

// No case of the table rests on a character about which the trimming a
// language is born with disagrees. These do.

#[test]
fn a_piece_is_trimmed_of_what_unicode_calls_white_space_and_of_nothing_else() {
    let cut =
        |text: &str| cut_chunk(text, 0, &five_and_one()).expect("0 is an offset of every text");
    // The next line (U+0085) has the property, and JavaScript's own trim
    // leaves it.
    assert_eq!(
        cut("\u{85} abc\u{3000}\u{85}"),
        Cut {
            piece: "abc".to_owned(),
            next: 7,
        }
    );
    // A unit separator (U+001F) does not have it, and Python's own strip
    // takes it.
    assert_eq!(
        cut("\u{1f}abc\u{1f}"),
        Cut {
            piece: "\u{1f}abc\u{1f}".to_owned(),
            next: 5,
        }
    );
    // Neither does the byte order mark (U+FEFF), which JavaScript's own trim
    // takes.
    assert_eq!(
        cut("\u{feff}abc\u{feff}"),
        Cut {
            piece: "\u{feff}abc\u{feff}".to_owned(),
            next: 5,
        }
    );
}
