//! The Tesseract engine, with the `tesseract` program installed on the path.
//!
//! What is held is what any build of the program reads: which words, in
//! which lines, and that each is inside its image. How sure the program was
//! and where exactly a box lies differ from one build to the next, and are
//! not held.

use std::path::Path;
use xynolog::protocol_data::smelter_extraction_cases;
use xynolog_smelter_extraction::ocr_engine::{OcrEngine, OcrRead};
use xynolog_smelter_extraction::pdf_reader::{PdfDocument, PdfReader, Pixels};
use xynolog_smelter_pdfium::PdfiumReader;
use xynolog_smelter_tesseract::TesseractEngine;

/// The image the table's legible scan paints, whose pixels say RECOVERED FROM
/// on one line and THE PIXELS on the next, decoded as the Smelter decodes it.
async fn legible() -> Pixels {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let table =
        smelter_extraction_cases(&protocol).expect("the extraction table is read as its type");
    let scan = protocol
        .join(&table.fixtures)
        .join(&table.held_beside.legible_scan);
    let content = std::fs::read(&scan).expect("the legible scan reads");
    let reader = PdfiumReader::new().expect("the PDFium reader is made");
    let Ok(document) = reader.open(content).await else {
        panic!("{} does not open", scan.display());
    };
    let placed = document
        .placed_images(1)
        .await
        .expect("the scan's images are read");
    let [image] = placed.as_slice() else {
        panic!("the scan paints {} images, and not one", placed.len());
    };
    document
        .decode(1, image)
        .await
        .expect("the scan's image is read")
        .expect("PDFium decoded the scan's image")
}

/// Three dark bars on white: a picture of three lines of text with no
/// character in it.
fn bars() -> Pixels {
    let (width, height) = (240_usize, 140_usize);
    let mut rgb = vec![0xFF; width * height * 3];
    for top in [20, 60, 100] {
        for y in top..top + 14 {
            rgb[(y * width + 20) * 3..(y * width + 220) * 3].fill(0x20);
        }
    }
    Pixels::new(240, 140, rgb).expect("the bars are an image")
}

/// The words of each line that has a word to be seen, in the order read. A
/// word of blank text is not one to be seen.
fn lines(read: &OcrRead) -> Vec<Vec<&str>> {
    read.paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.lines)
        .map(|line| {
            line.words
                .iter()
                .map(|word| word.text.as_str())
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

async fn engine() -> TesseractEngine {
    TesseractEngine::new()
        .await
        .expect("the Tesseract engine is made")
}

#[tokio::test]
async fn the_words_of_an_image_are_read_in_their_lines_and_each_is_inside_the_image() {
    let image = legible().await;
    let reads = engine().await.read(std::slice::from_ref(&image)).await;
    let [read] = reads
        .expect("the image is read")
        .try_into()
        .expect("one answer");
    assert_eq!(lines(&read), [["RECOVERED", "FROM"], ["THE", "PIXELS"]]);
    let (width, height) = (f64::from(image.width()), f64::from(image.height()));
    for line in read
        .paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.lines)
    {
        for rect in std::iter::once(&line.rect).chain(line.words.iter().map(|word| &word.rect)) {
            assert!(
                0.0 <= rect.x0 && rect.x0 < rect.x1 && rect.x1 <= width,
                "{rect:?}"
            );
            assert!(
                0.0 <= rect.y0 && rect.y0 < rect.y1 && rect.y1 <= height,
                "{rect:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_image_with_no_character_in_it_is_read_as_no_word() {
    let reads = engine().await.read(&[bars()]).await;
    let [read] = reads
        .expect("the image is read")
        .try_into()
        .expect("one answer");
    assert!(lines(&read).is_empty(), "{read:?}");
}

#[tokio::test]
async fn each_image_has_an_answer_of_its_own_in_the_order_of_the_images() {
    let reads = engine()
        .await
        .read(&[bars(), legible().await, bars()])
        .await
        .expect("the images are read");
    let found: Vec<Vec<Vec<&str>>> = reads.iter().map(lines).collect();
    assert_eq!(
        found,
        [
            vec![],
            vec![vec!["RECOVERED", "FROM"], vec!["THE", "PIXELS"]],
            vec![]
        ]
    );
}

#[tokio::test]
async fn the_stamp_is_the_program_s_version_and_its_english_data_s() {
    let engine = engine().await;
    let stamp = engine.stamp();
    let (program, data) = stamp
        .split_once("+eng-")
        .unwrap_or_else(|| panic!("the stamp {stamp:?} names no English data"));
    let version = program
        .strip_prefix("tesseract-")
        .unwrap_or_else(|| panic!("the stamp {stamp:?} does not begin with tesseract-"));
    assert!(
        !version.is_empty() && !version.contains(char::is_whitespace),
        "{stamp:?}"
    );
    assert!(
        data.len() == 8
            && data
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "{stamp:?}"
    );
}
