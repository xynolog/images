//! The PDFium reader, with the real PDFium under it, over the fixtures in the
//! directory Protocol's extraction table names.
//!
//! What is held here is what PDFium hands over of a real file, which no
//! scripted reader can say: the words it finds and where a line ends, where a
//! word is put, a form's widgets, the images a page paints and their pixels,
//! and the two ways a document does not open. Protocol's
//! `tools/fixtures/scripts/make-pdf-fixtures.py` says what each fixture draws.
//!
//! No fixture has a colour in it, and a bitmap of PDFium's is blue first. So
//! one document is made here: a page that paints an image of four pixels, each
//! of another colour, which says whether a pixel's bytes and an image's rows
//! are handed over in the right order.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::task::JoinSet;
use xynolog::protocol_data::{SmelterExtractionCases, smelter_extraction_cases};
use xynolog_smelter_extraction::pdf_reader::{
    FormField, Matrix, PdfDocument, PdfReader, Pixels, PlacedImage, Run, Unopened,
};
use xynolog_smelter_pdfium::{PdfiumDocument, PdfiumReader};

/// The words drawn on each page of a fixture, in the order they are read. A
/// value of a form's field is not drawn.
const DRAWN: [(&str, &[&[&str]]); 11] = [
    (
        "single-line.pdf",
        &[&["known", "phrase", "from", "fixture"]],
    ),
    (
        "multi-line.pdf",
        &[&[
            "first", "line", "of", "text", "second", "line", "of", "text", "third", "line", "of",
            "text",
        ]],
    ),
    (
        "multi-page.pdf",
        &[
            &["content", "on", "page", "one"],
            &["content", "on", "page", "two"],
        ],
    ),
    ("form.pdf", &[&["Policy", "Application"]]),
    ("mixed.pdf", &[&["native", "page", "text"], &[]]),
    ("scanned.pdf", &[&[]]),
    ("scanned-image.pdf", &[&[]]),
    ("scanned-jpeg.pdf", &[&[]]),
    ("scanned-placed.pdf", &[&[]]),
    ("shared-image.pdf", &[&[], &[]]),
    ("legible-scan.pdf", &[&[]]),
];

/// The words drawn on the one page of a fixture whose columns no reader is
/// held to an order of, a space between two.
const DRAWN_IN_SOME_ORDER: [(&str, &str); 2] = [
    (
        "multi-column.pdf",
        "left column line one left column line two right column line one right column line two",
    ),
    (
        "table.pdf",
        "Treatment Responders p-value Drug A 12% 0.03 Drug B 9% 0.21 Placebo 4% 0.88",
    ),
];

/// How many pixels wide and high the image of bars is.
const BARS: (u32, u32) = (240, 140);

const WHOLE_PAGE: [f64; 6] = [612.0, 0.0, 0.0, 792.0, 0.0, 0.0];

/// The images each page of a fixture paints: the width and the height of each
/// in pixels, and the matrix that places it.
type Painted = &'static [&'static [(u32, u32, [f64; 6])]];

const PAINTED: [(&str, Painted); 8] = [
    ("single-line.pdf", &[&[]]),
    ("scanned.pdf", &[&[]]),
    ("scanned-image.pdf", &[&[(240, 140, WHOLE_PAGE)]]),
    (
        "scanned-placed.pdf",
        &[&[(240, 140, [300.0, 0.0, 0.0, 400.0, 100.0, 200.0])]],
    ),
    ("scanned-jpeg.pdf", &[&[(8, 8, WHOLE_PAGE)]]),
    ("mixed.pdf", &[&[], &[(240, 140, WHOLE_PAGE)]]),
    (
        "shared-image.pdf",
        &[&[(240, 140, WHOLE_PAGE)], &[(240, 140, WHOLE_PAGE)]],
    ),
    (
        "legible-scan.pdf",
        &[&[(1600, 560, [552.0, 0.0, 0.0, 193.0, 30.0, 480.0])]],
    ),
];

/// The widgets of `form.pdf` in the order its page has them: each field's
/// name and value, and its widget's x, y, width and height.
const WIDGETS: [(&str, &str, [f64; 4]); 4] = [
    (
        "policy.holderName",
        "Ada Lovelace",
        [71.5, 699.5, 201.0, 21.0],
    ),
    (
        "policy.coverageAmount",
        "$250,000",
        [71.5, 659.5, 201.0, 21.0],
    ),
    ("policy.state", "NY", [71.5, 619.5, 101.0, 21.0]),
    ("policy.notes", "", [71.5, 579.5, 201.0, 21.0]),
];

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255, 255, 255];

/// The dictionary of an image of two pixels by two, each three bytes: red,
/// green and blue.
const FOUR_PIXELS: &str =
    "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8";

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

fn table() -> SmelterExtractionCases {
    smelter_extraction_cases(&protocol()).expect("the extraction table is read as its type")
}

fn fixtures() -> PathBuf {
    protocol().join(table().fixtures)
}

fn fixture(name: &str) -> Vec<u8> {
    let path = fixtures().join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{} reads: {error}", path.display()))
}

fn reader() -> PdfiumReader {
    PdfiumReader::new().expect("the PDFium reader is made")
}

async fn opened(content: Vec<u8>) -> PdfiumDocument {
    match reader().open(content).await {
        Ok(document) => document,
        Err(unopened) => panic!("the document did not open: {unopened:?}"),
    }
}

async fn every_run(document: &PdfiumDocument) -> Vec<Vec<Run>> {
    let mut pages = Vec::new();
    for page in 1..=document.page_count() {
        pages.push(document.runs(page).await.expect("the page's runs are read"));
    }
    pages
}

async fn every_image(document: &PdfiumDocument) -> Vec<Vec<PlacedImage>> {
    let mut pages = Vec::new();
    for page in 1..=document.page_count() {
        pages.push(
            document
                .placed_images(page)
                .await
                .expect("the page's images are read"),
        );
    }
    pages
}

/// The one image a page paints, decoded.
async fn only_image(document: &PdfiumDocument, page: u64) -> Pixels {
    let placed = document
        .placed_images(page)
        .await
        .expect("the page's images are read");
    let [image] = placed.as_slice() else {
        panic!("page {page} paints {} images, and not one", placed.len());
    };
    document
        .decode(page, image)
        .await
        .expect("the image is read")
        .expect("PDFium decoded the image")
}

fn words(pages: &[Vec<Run>]) -> Vec<Vec<&str>> {
    pages
        .iter()
        .map(|page| page.iter().map(|run| run.text.as_str()).collect())
        .collect()
}

/// The red, green and blue of the pixel `x` from the left and `y` from the top.
fn pixel(pixels: &Pixels, x: u32, y: u32) -> [u8; 3] {
    let at = ((y * pixels.width() + x) * 3) as usize;
    pixels.rgb()[at..at + 3]
        .try_into()
        .expect("a pixel is three bytes")
}

fn near(found: f64, wanted: f64, within: f64) -> bool {
    (found - wanted).abs() <= within
}

fn matrix(found: &Matrix) -> [f64; 6] {
    [found.a, found.b, found.c, found.d, found.e, found.f]
}

/// A stream object of a PDF: its dictionary, which is given without its
/// length, and its bytes.
fn stream(dictionary: &str, data: &[u8]) -> Vec<u8> {
    let mut object = format!("<< {dictionary} /Length {} >>\nstream\n", data.len()).into_bytes();
    object.extend_from_slice(data);
    object.extend_from_slice(b"\nendstream");
    object
}

/// A PDF of `objects`, numbered from 1, the first of which is its catalog,
/// with the table of where each begins.
fn pdf_of(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut body = b"%PDF-1.4\n".to_vec();
    let mut begins = Vec::new();
    for (number, object) in (1..).zip(objects) {
        begins.push(body.len());
        body.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        body.extend_from_slice(object);
        body.extend_from_slice(b"\nendobj\n");
    }
    let table = body.len();
    let size = objects.len() + 1;
    body.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for begin in begins {
        body.extend_from_slice(format!("{begin:010} 00000 n \n").as_bytes());
    }
    body.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n").as_bytes(),
    );
    body
}

/// A page that paints one image of two pixels by two: red and green above,
/// blue and white below.
fn four_colours() -> Vec<u8> {
    let page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>";
    pdf_of(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page.to_vec(),
        stream(FOUR_PIXELS, &[RED, GREEN, BLUE, WHITE].concat()),
        stream("", b"q 20 0 0 10 30 40 cm /Im0 Do Q"),
    ])
}

// ── Runs ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn the_runs_of_each_page_are_the_words_drawn_on_it_in_the_order_they_are_read() {
    for (name, drawn) in DRAWN {
        let document = opened(fixture(name)).await;
        let pages = every_run(&document).await;
        assert_eq!(words(&pages), drawn, "{name}");
    }
}

#[tokio::test]
async fn the_runs_of_a_page_of_columns_are_the_words_drawn_on_it() {
    for (name, drawn) in DRAWN_IN_SOME_ORDER {
        let document = opened(fixture(name)).await;
        let pages = every_run(&document).await;
        let [page] = words(&pages).try_into().expect("the fixture is one page");
        let mut found = page;
        found.sort_unstable();
        let mut wanted: Vec<&str> = drawn.split(' ').collect();
        wanted.sort_unstable();
        assert_eq!(found, wanted, "{name}");
    }
}

#[tokio::test]
async fn a_run_ends_a_line_where_the_page_begins_another() {
    let document = opened(fixture("multi-line.pdf")).await;
    let [page]: [Vec<Run>; 1] = every_run(&document)
        .await
        .try_into()
        .expect("the fixture is one page");
    // Each line is four words. Nothing is said of the last run of the page: no
    // line begins after it.
    let ending: Vec<usize> = page[..11]
        .iter()
        .enumerate()
        .filter(|(_, run)| run.ends_line)
        .map(|(at, _)| at)
        .collect();
    assert_eq!(ending, [3, 7]);
}

#[tokio::test]
async fn a_run_is_placed_by_its_baseline_and_is_as_high_as_its_font() {
    let document = opened(fixture("single-line.pdf")).await;
    let [page]: [Vec<Run>; 1] = every_run(&document)
        .await
        .try_into()
        .expect("the fixture is one page");
    let (known, phrase) = (&page[0], &page[1]);
    // The line is drawn from (72, 720) in Helvetica of 12 points, in which
    // `known` is 34.68 points wide.
    assert!(near(known.x, 72.0, 0.01), "{known:?}");
    assert!(near(known.y, 720.0, 0.01), "{known:?}");
    assert!(near(known.height, 12.0, 0.01), "{known:?}");
    assert!(near(known.width, 34.68, 0.5), "{known:?}");
    assert!(page.iter().all(|run| near(run.y, 720.0, 0.01)), "{page:?}");
    // A word ends before the next begins, and a space is between them.
    assert!(known.x + known.width < phrase.x, "{known:?} {phrase:?}");
    assert!(
        page.windows(2).all(|pair| pair[0].x <= pair[1].x),
        "{page:?}"
    );
}

// ── The form ──────────────────────────────────────────────────────────

#[tokio::test]
async fn every_widget_of_a_form_is_handed_over_with_its_whole_name_its_value_and_its_rectangle() {
    let document = opened(fixture("form.pdf")).await;
    let fields: Vec<FormField> = document.form_fields().await.expect("the form is read");
    let names: Vec<&str> = fields.iter().map(|field| field.name.as_str()).collect();
    let wanted: Vec<&str> = WIDGETS.iter().map(|(name, _, _)| *name).collect();
    assert_eq!(names, wanted);
    for (field, (_, value, [x, y, width, height])) in fields.iter().zip(WIDGETS) {
        // A field with no value is handed over with an empty one.
        assert_eq!((field.value.as_str(), field.page), (value, 1), "{field:?}");
        assert!(near(field.x, x, 0.01), "{field:?}");
        assert!(near(field.y, y, 0.01), "{field:?}");
        assert!(near(field.width, width, 0.01), "{field:?}");
        assert!(near(field.height, height, 0.01), "{field:?}");
    }
}

#[tokio::test]
async fn a_document_with_no_form_has_no_fields() {
    let document = opened(fixture("single-line.pdf")).await;
    assert_eq!(document.form_fields().await, Ok(Vec::new()));
}

// ── Images ────────────────────────────────────────────────────────────

#[tokio::test]
async fn the_images_of_each_page_are_those_it_paints_with_their_size_and_their_matrix() {
    for (name, painted) in PAINTED {
        let document = opened(fixture(name)).await;
        let pages = every_image(&document).await;
        let found: Vec<Vec<(usize, u32, u32)>> = pages
            .iter()
            .map(|page| {
                page.iter()
                    .map(|image| (image.index, image.width, image.height))
                    .collect()
            })
            .collect();
        let wanted: Vec<Vec<(usize, u32, u32)>> = painted
            .iter()
            .map(|page| {
                page.iter()
                    .enumerate()
                    .map(|(at, (width, height, _))| (at, *width, *height))
                    .collect()
            })
            .collect();
        assert_eq!(found, wanted, "{name}");
        for (page, painted) in pages.iter().zip(painted) {
            for (image, (_, _, placing)) in page.iter().zip(painted.iter()) {
                let placed = matrix(&image.matrix);
                assert!(
                    placed
                        .iter()
                        .zip(placing)
                        .all(|(found, wanted)| near(*found, *wanted, 0.001)),
                    "{name}: {placed:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_decoded_image_is_three_bytes_for_each_pixel_with_its_top_row_first() {
    let document = opened(fixture("scanned-image.pdf")).await;
    let bars = only_image(&document, 1).await;
    assert_eq!((bars.width(), bars.height()), BARS);
    assert_eq!(bars.rgb().len(), 240 * 140 * 3);
    // The bars are rows 20 to 33, 60 to 73 and 100 to 113 from the top, from
    // 20 to 219 across: read from the bottom, row 25 is white.
    assert!(pixel(&bars, 100, 25).iter().all(|value| *value < 64));
    assert!(pixel(&bars, 100, 119).iter().all(|value| *value > 192));
    assert!(pixel(&bars, 0, 0).iter().all(|value| *value > 192));
}

#[tokio::test]
async fn a_jpeg_image_is_decoded_to_pixels() {
    let document = opened(fixture("scanned-jpeg.pdf")).await;
    let grey = only_image(&document, 1).await;
    assert_eq!(
        (grey.width(), grey.height(), grey.rgb().len()),
        (8, 8, 8 * 8 * 3)
    );
    let [red, green, blue] = pixel(&grey, 0, 0);
    assert!(red == green && green == blue, "{:?}", [red, green, blue]);
}

#[tokio::test]
async fn an_image_two_pages_paint_is_decoded_for_each() {
    let document = opened(fixture("shared-image.pdf")).await;
    let first = only_image(&document, 1).await;
    let second = only_image(&document, 2).await;
    assert_eq!(first, second);
    assert_eq!(first.rgb().len(), 240 * 140 * 3);
}

#[tokio::test]
async fn a_pixel_is_red_then_green_then_blue_and_a_row_has_no_bytes_after_its_pixels() {
    let document = opened(four_colours()).await;
    let placed = document
        .placed_images(1)
        .await
        .expect("the page's images are read");
    let [image] = placed.as_slice() else {
        panic!("the page paints {} images, and not one", placed.len());
    };
    assert_eq!((image.width, image.height), (2, 2));
    assert!(
        matrix(&image.matrix)
            .iter()
            .zip([20.0, 0.0, 0.0, 10.0, 30.0, 40.0])
            .all(|(found, wanted)| near(*found, wanted, 0.001)),
        "{:?}",
        image.matrix
    );
    assert_eq!(
        only_image(&document, 1).await,
        Pixels::new(2, 2, [RED, GREEN, BLUE, WHITE].concat()).expect("four pixels")
    );
}

// ── Documents ─────────────────────────────────────────────────────────

#[tokio::test]
async fn a_document_that_asks_for_a_password_is_encrypted() {
    let asked = reader().open(fixture(&table().held_beside.encrypted)).await;
    assert!(
        matches!(asked, Err(Unopened::Encrypted(_))),
        "{:?}",
        asked.err()
    );
}

#[tokio::test]
async fn bytes_that_are_no_pdf_are_unreadable() {
    let asked = reader().open(b"not a pdf at all".to_vec()).await;
    assert!(
        matches!(asked, Err(Unopened::Unreadable(_))),
        "{:?}",
        asked.err()
    );
}

#[tokio::test]
async fn a_document_says_how_many_pages_it_has_and_has_no_page_outside_them() {
    let document = Arc::new(opened(fixture("multi-page.pdf")).await);
    assert_eq!(document.page_count(), 2);
    for page in [0, 3] {
        let asked = Arc::clone(&document);
        let runs = tokio::spawn(async move { asked.runs(page).await.map(drop) });
        let asked = Arc::clone(&document);
        let images = tokio::spawn(async move { asked.placed_images(page).await.map(drop) });
        for call in [runs.await, images.await] {
            let panic = call
                .expect_err("a page the document does not have was read")
                .into_panic();
            let said = panic.downcast_ref::<String>().expect("the panic says why");
            assert_eq!(*said, format!("the document has no page {page}"));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calls_made_at_once_from_several_tasks_all_answer() {
    // Each task opens a document of its own, on a reader of its own: PDFium
    // takes them one at a time.
    let mut tasks = JoinSet::new();
    for (name, drawn) in DRAWN.into_iter().chain(DRAWN).chain(DRAWN) {
        tasks.spawn(async move {
            let document = opened(fixture(name)).await;
            let pages = every_run(&document).await;
            assert_eq!(words(&pages), drawn, "{name}");
        });
    }
    while let Some(done) = tasks.join_next().await {
        done.expect("the task answered");
    }
}

#[tokio::test]
async fn calls_made_at_once_of_one_document_all_answer() {
    let document = opened(fixture("mixed.pdf")).await;
    let (first, second, unpainted, painted) = tokio::join!(
        document.runs(1),
        document.runs(2),
        document.placed_images(1),
        document.placed_images(2)
    );
    let first = first.expect("page 1's runs are read");
    assert_eq!(
        first
            .iter()
            .map(|run| run.text.as_str())
            .collect::<Vec<_>>(),
        ["native", "page", "text"]
    );
    assert_eq!((second, unpainted), (Ok(Vec::new()), Ok(Vec::new())));
    let painted = painted.expect("page 2's images are read");
    let [image] = painted.as_slice() else {
        panic!("page 2 paints {} images, and not one", painted.len());
    };
    assert_eq!((image.width, image.height), BARS);
}
