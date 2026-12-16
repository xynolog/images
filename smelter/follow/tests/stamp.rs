//! The stamp entries of the anchored-text store are written under, by
//! itself: the reader's stamp and the engine's, each from itself. A reader
//! and an engine that read nothing stand in for the real ones here. What
//! stamp a real one states is held by its own tests.

use std::collections::BTreeSet;

use xynolog_smelter_extraction::extraction::PdfExtractor;
use xynolog_smelter_extraction::scripted::{ScriptedOcrEngine, ScriptedPdfReader};
use xynolog_smelter_follow::anchored::stamp_of;

fn extractor(reader: &str, engine: &str) -> PdfExtractor<ScriptedPdfReader, ScriptedOcrEngine> {
    PdfExtractor::new(
        ScriptedPdfReader::new(reader, Vec::new()),
        ScriptedOcrEngine::new(engine, Vec::new()),
    )
}

#[test]
fn the_stamp_is_the_readers_stamp_and_the_engines_and_names_no_version_of_the_smelter() {
    assert_eq!(
        stamp_of(&extractor("scripted-reader-1", "scripted-engine-1")),
        "scripted-reader-1+scripted-engine-1"
    );
}

#[test]
fn each_part_is_carried_whole_and_the_parts_are_joined_by_a_plus() {
    let stamp = stamp_of(&extractor(
        "pdfium-156.0.8076.0+pdfium-render-0.9.7",
        "tesseract-5.5.2+eng-daa0c97d",
    ));
    assert_eq!(
        stamp,
        "pdfium-156.0.8076.0+pdfium-render-0.9.7+tesseract-5.5.2+eng-daa0c97d"
    );
}

#[test]
fn another_reader_or_another_engine_is_another_stamp() {
    let stamps: BTreeSet<String> = [
        ("reader-1", "engine-1"),
        ("reader-2", "engine-1"),
        ("reader-1", "engine-2"),
    ]
    .into_iter()
    .map(|(reader, engine)| stamp_of(&extractor(reader, engine)))
    .collect();
    assert_eq!(stamps.len(), 3);
}

#[test]
fn making_the_stamp_opens_no_document_and_reads_no_image() {
    let extractor = extractor("reader-1", "engine-1");
    stamp_of(&extractor);
    assert!(extractor.reader().opened().is_empty());
    assert!(extractor.engine().asked().is_empty());
}
