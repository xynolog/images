//! The Rust reader reads every document of Protocol's extraction table as the
//! Python reader read it, number for number: tests/python-reader.json is what
//! the Python reader read (see its `$comment`), and every float is compared as
//! its bits.
//!
//! What is compared is what the reader hands over, as the record states it:
//! whether a document opens, its runs, the text and items `anchor_runs` makes
//! of each page, its form's fields, and its images, with the SHA-256 of each
//! one's pixels. A change of the PDFium smelter/pdfium/pdfium.json pins that
//! reads any document otherwise fails here, naming the document and what
//! differs. The dump this test made is written to cargo's temporary directory
//! for tests, as `rust-reader.json`.
//!
//! A document is found by its SHA-256 among the fixtures and the bytes of the
//! table's cases that are text; and every one of those is in the record, so a
//! document added to the table is not passed over.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use xynolog::protocol_data::{
    SmelterExtractionCasesBytes, SmelterExtractionCasesCasesItem, smelter_extraction_cases,
};
use xynolog_smelter_extraction::anchoring::anchor_runs;
use xynolog_smelter_extraction::pdf_reader::{PdfDocument, PdfReader, Run, Unopened};
use xynolog_smelter_pdfium::{PdfiumDocument, PdfiumReader};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// A float as its IEEE-754 bits, big-endian, in hex.
fn bits(value: f64) -> Value {
    Value::String(format!("{:016x}", value.to_bits()))
}

const UNREADABLE: &str = "PdfUnreadable";

fn failed(name: &str) -> Value {
    json!({ "error": name })
}

/// Every document the table reads with PDFium, by its SHA-256: each fixture,
/// and the bytes of each case that gives them as text.
fn documents() -> BTreeMap<String, Vec<u8>> {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let table =
        smelter_extraction_cases(&protocol).expect("the extraction table is read as its type");
    let fixtures = protocol.join(&table.fixtures);
    let mut documents = BTreeMap::new();
    for entry in std::fs::read_dir(&fixtures)
        .unwrap_or_else(|error| panic!("{} reads: {error}", fixtures.display()))
    {
        let path = entry.expect("an entry of the fixtures reads").path();
        if path.extension().is_some_and(|extension| extension == "pdf") {
            let content = std::fs::read(&path).expect("a fixture reads");
            documents.insert(sha256(&content), content);
        }
    }
    for case in &table.cases {
        if let SmelterExtractionCasesCasesItem::BytesDeclined(case) = case
            && let SmelterExtractionCasesBytes::Utf8(made) = &case.bytes
        {
            let content = made.utf8.as_bytes().to_vec();
            documents.insert(sha256(&content), content);
        }
    }
    documents
}

fn run_json(run: &Run) -> Value {
    json!({
        "text": run.text,
        "x": bits(run.x),
        "y": bits(run.y),
        "width": bits(run.width),
        "height": bits(run.height),
        "ends_line": run.ends_line,
    })
}

/// What the reader reads of one document, in the record's shape.
async fn dump(reader: &PdfiumReader, name: &str, content: &[u8]) -> Value {
    let mut entry = Map::new();
    entry.insert("name".to_owned(), json!(name));
    entry.insert("sha256".to_owned(), json!(sha256(content)));
    let document: PdfiumDocument = match reader.open(content.to_vec()).await {
        Ok(document) => document,
        Err(Unopened::Encrypted(_)) => {
            entry.insert("open".to_owned(), failed("PdfEncrypted"));
            return Value::Object(entry);
        }
        Err(Unopened::Unreadable(_)) => {
            entry.insert("open".to_owned(), failed(UNREADABLE));
            return Value::Object(entry);
        }
    };
    entry.insert("open".to_owned(), json!({ "pages": document.page_count() }));
    let (mut runs, mut anchored, mut images) = (Vec::new(), Vec::new(), Vec::new());
    let mut layer = String::new();
    for page in 1..=document.page_count() {
        match document.runs(page).await {
            Ok(read) => {
                let text = anchor_runs(&read, page);
                layer.push_str(&text.text);
                layer.push('\n');
                runs.push(Value::Array(read.iter().map(run_json).collect()));
                let items: Vec<Value> = text
                    .items
                    .iter()
                    .map(|item| {
                        json!([
                            item.start,
                            item.end,
                            item.page,
                            bits(item.x),
                            bits(item.y),
                            bits(item.width),
                            bits(item.height)
                        ])
                    })
                    .collect();
                anchored.push(json!({ "text": text.text, "items": items }));
            }
            Err(_) => {
                runs.push(failed(UNREADABLE));
                anchored.push(failed(UNREADABLE));
            }
        }
        images.push(page_images(&document, page).await);
    }
    entry.insert("runs".to_owned(), Value::Array(runs));
    entry.insert("anchored".to_owned(), Value::Array(anchored));
    entry.insert("text".to_owned(), json!(layer));
    let fields = match document.form_fields().await {
        Ok(fields) => Value::Array(
            fields
                .iter()
                .map(|field| {
                    json!({
                        "name": field.name,
                        "value": field.value,
                        "page": field.page,
                        "x": bits(field.x),
                        "y": bits(field.y),
                        "width": bits(field.width),
                        "height": bits(field.height),
                    })
                })
                .collect(),
        ),
        Err(_) => failed(UNREADABLE),
    };
    entry.insert("fields".to_owned(), fields);
    entry.insert("images".to_owned(), Value::Array(images));
    Value::Object(entry)
}

/// The images of one page, each decoded, in the record's shape.
async fn page_images(document: &PdfiumDocument, page: u64) -> Value {
    let Ok(placed) = document.placed_images(page).await else {
        return failed(UNREADABLE);
    };
    let mut images = Vec::new();
    for image in &placed {
        let Ok(pixels) = document.decode(page, image).await else {
            return failed(UNREADABLE);
        };
        let matrix = &image.matrix;
        let placing: Vec<Value> = [matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f]
            .into_iter()
            .map(bits)
            .collect();
        let decoded = pixels.map(|pixels| {
            json!({
                "width": pixels.width(),
                "height": pixels.height(),
                "sha256": sha256(pixels.rgb()),
            })
        });
        images.push(json!({
            "index": image.index,
            "width": image.width,
            "height": image.height,
            "matrix": placing,
            "pixels": decoded,
        }));
    }
    Value::Array(images)
}

#[tokio::test]
async fn every_document_is_read_as_the_python_reader_read_it() {
    let record: Value =
        serde_json::from_str(include_str!("python-reader.json")).expect("the record is JSON");
    let recorded = record["documents"]
        .as_array()
        .expect("the record's documents are a list");
    let mut documents = documents();
    let reader = PdfiumReader::new().expect("the PDFium reader is made");
    let (mut dumped, mut differing) = (Vec::new(), Vec::new());
    for entry in recorded {
        let name = entry["name"].as_str().expect("a document has a name");
        let digest = entry["sha256"].as_str().expect("a document has a sha256");
        let content = documents.remove(digest).unwrap_or_else(|| {
            panic!("the table has no document {name} with the sha256 {digest}: the record is of another table")
        });
        let read = dump(&reader, name, &content).await;
        let members: Vec<&String> = entry
            .as_object()
            .expect("a document is an object")
            .iter()
            .filter(|(member, value)| read.get(member.as_str()) != Some(value))
            .map(|(member, _)| member)
            .collect();
        if !members.is_empty() || read.as_object().map(Map::len) != entry.as_object().map(Map::len)
        {
            differing.push(format!("{name}: {members:?}"));
        }
        dumped.push(read);
    }
    let written = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-reader.json");
    std::fs::write(
        &written,
        serde_json::to_string_pretty(&json!({ "documents": dumped })).expect("the dump is JSON"),
    )
    .expect("the dump is written");
    assert!(
        documents.is_empty(),
        "the record has no reading of the table's documents with the sha256 {:?}",
        documents.keys().collect::<Vec<_>>()
    );
    assert!(
        differing.is_empty(),
        "the Rust reader read these documents otherwise than the Python reader, in these members; its reading is {}:\n{}",
        written.display(),
        differing.join("\n")
    );
}
