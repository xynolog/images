//! What deriving a PDF's text comes to, held to Protocol's extraction table
//! (`specs/src/smelter/extraction-cases.json`) with the reader and the engine
//! the Smelter runs: PDFium, and the `tesseract` program.
//!
//! The table is the one every Smelter runs: a document is sorted into the same
//! class, read the same way and declined by the same name, whoever reads it.
//! Nothing is stood in for here, since a table run against a stand-in holds
//! nothing. The documents are the files in the directory the table's
//! `fixtures` names.
//!
//! The table's `heldBeside` names two documents it has no case of: one that
//! asks for a password, and a scan whose pixels have words in them. Each has a
//! test here of its own.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;
use xynolog::protocol_data::{
    SmelterExtractionCases, SmelterExtractionCasesBytes, SmelterExtractionCasesCasesItem,
    SmelterExtractionCasesRead, smelter_extraction_cases,
};
use xynolog::text_offsets::Offsets;
use xynolog::types::{
    ExtractedText, ExtractionDeclinedReason, ExtractionMethod, ExtractionOutcome, PdfClass,
};
use xynolog_smelter_extraction::extraction::PdfExtractor;
use xynolog_smelter_pdfium::PdfiumReader;
use xynolog_smelter_tesseract::TesseractEngine;

/// How long deriving one document may take: long enough for the engine to
/// start and to read a page's images.
const WITHIN: Duration = Duration::from_secs(60);

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

fn table() -> SmelterExtractionCases {
    smelter_extraction_cases(&protocol()).expect("the extraction table is read as its type")
}

fn fixtures(table: &SmelterExtractionCases) -> PathBuf {
    protocol().join(&table.fixtures)
}

fn committed(table: &SmelterExtractionCases, name: &str) -> Vec<u8> {
    let path = fixtures(table).join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{} reads: {error}", path.display()))
}

/// A count the table states, as the count it is.
fn count(stated: i64) -> u64 {
    u64::try_from(stated).unwrap_or_else(|_| panic!("{stated} is no count"))
}

/// What the Smelter's own reader and engine derive of a document.
async fn derived(document: Vec<u8>) -> ExtractionOutcome {
    let reader = PdfiumReader::new().expect("the PDFium reader is made");
    let engine = TesseractEngine::new()
        .await
        .expect("the Tesseract engine is made");
    let extractor = PdfExtractor::new(reader, engine);
    tokio::time::timeout(WITHIN, extractor.extract(document))
        .await
        .unwrap_or_else(|_| panic!("the document was not derived within {WITHIN:?}"))
        .expect("the engine does not fail")
}

/// How many items on a page select a stretch of the text that has a word in it.
fn items_having(outcome: &ExtractedText, word: &str, page: u64) -> usize {
    let text = Offsets::of(&outcome.text);
    outcome
        .items
        .iter()
        .filter(|item| item.page == page)
        .filter(|item| {
            let at = |stated| usize::try_from(stated).expect("an item's offset fits in a usize");
            text.between(at(item.start), at(item.end))
                .is_some_and(|stretch| stretch.contains(word))
        })
        .count()
}

/// Whether `line` has every one of `cells`, each after the one before it.
fn in_order(line: &str, cells: &[String]) -> bool {
    let mut rest = line;
    for cell in cells {
        match rest.find(cell.as_str()) {
            Some(at) => rest = &rest[at + cell.len()..],
            None => return false,
        }
    }
    true
}

/// Where a read document's outcome differs from what its case states, each as
/// a line.
fn differences(case: &SmelterExtractionCasesRead, outcome: &ExtractionOutcome) -> Vec<String> {
    let ExtractionOutcome::ExtractedText(read) = outcome else {
        return vec![format!("declined, and not read: {outcome:?}")];
    };
    let mut found = Vec::new();
    let class = read.pdf_class.as_ref().map(PdfClass::as_str);
    if class != Some(case.pdf_class.as_str()) {
        found.push(format!("pdfClass is {class:?}"));
    }
    if read.method.as_str() != case.method.as_str() {
        found.push(format!("method is {}", read.method.as_str()));
    }
    let unread = case
        .unread_pages
        .as_ref()
        .map(|pages| pages.iter().copied().map(count).collect::<Vec<_>>());
    if read.unread_pages != unread {
        found.push(format!("unreadPages is {:?}", read.unread_pages));
    }
    let pages: BTreeSet<u64> = read.items.iter().map(|item| item.page).collect();
    if pages.len() as u64 != count(case.pages_with_items) {
        found.push(format!("the pages with items are {pages:?}"));
    }
    for word in &case.words {
        if !read.text.contains(word.as_str()) {
            found.push(format!("the text has no {word:?}"));
        }
    }
    for unwanted in case.absent.iter().flatten() {
        if read.text.contains(unwanted.as_str()) {
            found.push(format!("the text has the absent {unwanted:?}"));
        }
    }
    let lines: Vec<&str> = read.text.split('\n').collect();
    for row in case.rows.iter().flatten() {
        if !lines.iter().any(|line| in_order(line, row)) {
            found.push(format!("no line has the row {row:?}"));
        }
    }
    for (word, page) in case.on_page.iter().flatten() {
        if items_having(read, word, count(*page)) == 0 {
            found.push(format!("no item on page {page} has the word {word:?}"));
        }
    }
    if !found.is_empty() {
        found.push(format!("the text is {:?}", read.text));
    }
    found
}

#[tokio::test]
async fn every_document_of_the_table_comes_to_what_the_table_states_of_it() {
    let table = table();
    assert!(
        !table.cases.is_empty(),
        "the extraction table has no cases: a gate that runs nothing passes on silence"
    );
    let mut failures = Vec::new();
    for case in &table.cases {
        let (why, found) = match case {
            SmelterExtractionCasesCasesItem::Read(case) => {
                let outcome = derived(committed(&table, &case.fixture)).await;
                (&case.why, differences(case, &outcome))
            }
            SmelterExtractionCasesCasesItem::FileDeclined(case) => {
                let outcome = derived(committed(&table, &case.fixture)).await;
                (&case.why, declined_as(case.declined.as_str(), &outcome))
            }
            SmelterExtractionCasesCasesItem::BytesDeclined(case) => {
                let document = match &case.bytes {
                    SmelterExtractionCasesBytes::Utf8(made) => made.utf8.as_bytes().to_vec(),
                    // A document of that many bytes, whatever they are: it is
                    // declined by its size, and no byte of it is read.
                    SmelterExtractionCasesBytes::Length(made) => {
                        vec![0; usize::try_from(made.length).expect("a length is a size")]
                    }
                };
                let outcome = derived(document).await;
                (&case.why, declined_as(case.declined.as_str(), &outcome))
            }
        };
        if !found.is_empty() {
            failures.push(format!("{why}:\n    {}", found.join("\n    ")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases came to something else:\n{}",
        failures.len(),
        table.cases.len(),
        failures.join("\n")
    );
}

/// Where an outcome is not the document declined by the name `stated`.
fn declined_as(stated: &str, outcome: &ExtractionOutcome) -> Vec<String> {
    match outcome {
        ExtractionOutcome::ExtractionDeclined(declined) if declined.declined.as_str() == stated => {
            Vec::new()
        }
        _ => vec![format!("declined as {stated}, and came to {outcome:?}")],
    }
}

#[test]
fn every_committed_fixture_has_a_case_in_the_table_or_beside_it() {
    let table = table();
    let mut made: Vec<String> = std::fs::read_dir(fixtures(&table))
        .expect("the fixtures directory reads")
        .map(|entry| {
            entry
                .expect("an entry of the fixtures directory reads")
                .file_name()
                .into_string()
                .expect("a fixture's name is text")
        })
        .filter(|name| name.ends_with(".pdf"))
        .collect();
    made.sort();
    let mut stated: Vec<String> = table
        .cases
        .iter()
        .filter_map(|case| match case {
            SmelterExtractionCasesCasesItem::Read(case) => Some(case.fixture.clone()),
            SmelterExtractionCasesCasesItem::FileDeclined(case) => Some(case.fixture.clone()),
            SmelterExtractionCasesCasesItem::BytesDeclined(_) => None,
        })
        .chain([
            table.held_beside.encrypted.clone(),
            table.held_beside.legible_scan.clone(),
        ])
        .collect();
    stated.sort();
    assert_eq!(stated, made);
}

#[tokio::test]
async fn a_document_that_asks_for_a_password_is_declined_as_encrypted() {
    let table = table();
    let outcome = derived(committed(&table, &table.held_beside.encrypted)).await;
    assert_eq!(
        declined_as(ExtractionDeclinedReason::Encrypted.as_str(), &outcome),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_scan_whose_pixels_have_words_is_read_by_the_engine_and_each_word_is_an_item_on_its_page()
{
    let table = table();
    let outcome = derived(committed(&table, &table.held_beside.legible_scan)).await;
    let ExtractionOutcome::ExtractedText(read) = &outcome else {
        panic!("declined: {outcome:?}");
    };
    assert_eq!(read.pdf_class, Some(PdfClass::B));
    assert_eq!(read.method, ExtractionMethod::Ocr);
    assert_eq!(read.unread_pages, None);
    for word in ["RECOVERED", "FROM", "THE", "PIXELS"] {
        assert!(
            read.text.contains(word),
            "the word {word} in {:?}",
            read.text
        );
        assert!(
            items_having(read, word, 1) > 0,
            "an item on page 1 that has the word {word}"
        );
    }
    // How sure the engine was is stated of every word that is an item, and
    // what it comes to is the engine's build's.
    let confidence = read
        .ocr_confidence
        .as_ref()
        .expect("how sure the engine was is stated");
    assert_eq!(confidence.total_words, read.items.len() as u64);
}
