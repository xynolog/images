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
