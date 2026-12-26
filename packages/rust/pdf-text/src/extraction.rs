//! A PDF's text, and where each word of it is on its pages; or the name the
//! document is declined by.
//!
//! A document is sorted into one class, and read that class's way:
//!
//! - **A**: its pages have text of their own, which is read.
//! - **B**: no page has text of its own. The images its pages paint are read
//!   by the OCR engine.
//! - **C**: some pages have text of their own and some have none. The first
//!   are read, the images of the others are read by the engine, and what the
//!   engine read follows the document's own text. `unread_pages` names each
//!   page nothing was read from.
//! - **D**: a page is a grid of cells, and is written as rows.
//! - **E**: a filled form. Each field's value is a line of the text, anchored
//!   to the field's widget.
//!
//! A document has one class. A filled form is E whatever else it is: a value
//! is nowhere else in the document, where a grid's cells are at worst read in
//! the order they were drawn. C is said of a document that would be A. A form
//! or a grid with pages that have no text keeps its class, and its pages are
//! read by the engine and named all the same.
//!
//! A document with no text to give is declined, by name: one of more than
//! `LARGEST_PDF_BYTES` bytes as `too-large`, one that asks for a password as
//! `encrypted`, one that does not open as `corrupt`, and one with no text of
//! its own whose images the engine reads nothing from as `no-text-layer`.
//!
//! White space is Unicode's White_Space property.

use crate::anchoring::anchor_runs;
use crate::floats::sum;
use crate::ocr_engine::{OcrEngine, OcrFailed};
use crate::ocr_text::{assemble, place};
use crate::pdf_reader::{
    FormField, Matrix, PdfDocument, PdfReader, PdfUnreadable, Pixels, PlacedImage, Unopened,
};
use crate::tables::{detect_table, render_table};
use crate::wire;
use std::collections::HashSet;
use std::fmt;
use xynolog::text_offsets::Offsets;
use xynolog::types::{
    ExtractedText, ExtractionDeclined, ExtractionDeclinedReason, ExtractionMethod,
    ExtractionOutcome, OcrConfidence, PdfClass, PdfTextItem,
};

/// The largest PDF that is opened, in bytes.
///
/// A PDF is packed, so its size bounds nothing of what it opens to. It is the
/// one number known before a reader is handed the file, though, and a
/// document over it is declined by it, before any byte is read. What a page's
/// images open to is bounded apart, image by image.
pub const LARGEST_PDF_BYTES: usize = 200 * 1024 * 1024;

/// The largest image that is decoded, in pixels.
///
/// A page of US Letter scanned at 600 dots to the inch is about 34 million
/// pixels, and an A0 sheet at 300 about 35 million: both are read. An ordinary
/// page at 300 is about 8 million. A decoded image is three bytes for each
/// pixel, 144 MB at the bound, beside what its reader holds while it decodes.
/// The images of one page are held, decoded, until the engine has read that
/// page's, and no longer: a scan of hundreds of pages is never held whole.
const LARGEST_IMAGE_PIXELS: u64 = 48_000_000;

/// A word the engine was less sure of than this, of 100, is counted among
/// those it was unsure of.
const LOW_CONFIDENCE: f64 = 60.0;

/// Why a document's text was not derived, where it was not declined: the
/// engine's failure, raised as it is.
#[derive(Debug, Clone, PartialEq)]
pub enum ExtractionFailed {
    /// The engine failed.
    Engine(OcrFailed),
    /// The engine answered for another number of images than it was handed.
    Answers { images: usize, answers: usize },
}

impl fmt::Display for ExtractionFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExtractionFailed::Engine(failed) => write!(f, "the OCR engine failed: {failed}"),
            ExtractionFailed::Answers { images, answers } => write!(
                f,
                "the OCR engine was handed {images} images and answered for {answers}"
            ),
        }
    }
}

impl std::error::Error for ExtractionFailed {}

/// What stops a document's derivation: a part its reader cannot read, which
/// declines it as `corrupt`, or the engine's failure.
enum Stopped {
    Unreadable,
    Failed(ExtractionFailed),
}

impl From<PdfUnreadable> for Stopped {
    fn from(_: PdfUnreadable) -> Stopped {
        Stopped::Unreadable
    }
}

impl From<ExtractionFailed> for Stopped {
    fn from(failed: ExtractionFailed) -> Stopped {
        Stopped::Failed(failed)
    }
}

/// One page's part of the text a document has of its own.
struct Page {
    number: u64,
    start: usize,
    /// Past the line feed that ends the page.
    end: usize,
    /// The page's words, their offsets into the document's text. None for a
    /// page that draws no text.
    items: Vec<PdfTextItem>,
}

/// The text a document has of its own: each page's, in order, and a line
/// feed after each.
struct Layer {
    text: String,
    pages: Vec<Page>,
}

impl Layer {
    /// Every word of the document's own text, page after page.
    fn items(&self) -> Vec<PdfTextItem> {
        self.pages
            .iter()
            .flat_map(|page| page.items.iter().cloned())
            .collect()
    }
}

/// What the engine read of some pages: the text, an item for each word, and
/// how sure the engine was of each word.
struct Recovered {
    text: String,
    items: Vec<PdfTextItem>,
    confidences: Vec<f64>,
}

/// `item`, whose text began at `from`, in a text where that begins at `to`:
/// the same word at the same place.
fn moved(item: &PdfTextItem, from: usize, to: usize) -> PdfTextItem {
    PdfTextItem {
        start: wire::stated(wire::offset(item.start) - from + to),
        end: wire::stated(wire::offset(item.end) - from + to),
        ..item.clone()
    }
}

fn declined(declined: ExtractionDeclinedReason) -> ExtractionOutcome {
    ExtractionOutcome::ExtractionDeclined(ExtractionDeclined::new(declined))
}

fn extracted(
    text: String,
    items: Vec<PdfTextItem>,
    method: ExtractionMethod,
    pdf_class: PdfClass,
) -> ExtractedText {
    ExtractedText {
        pdf_class: Some(pdf_class),
        ..ExtractedText::new(text, items, method)
    }
}

/// The text a document has of its own, page after page.
async fn layer(document: &impl PdfDocument) -> Result<Layer, PdfUnreadable> {
    let mut pages = Vec::new();
    let mut text = String::new();
    let mut length = 0;
    for number in 1..=document.page_count() {
        let anchored = anchor_runs(&document.runs(number).await?, number);
        let start = length;
        text.push_str(&anchored.text);
        text.push('\n');
        length += Offsets::of(&anchored.text).len() + 1;
        pages.push(Page {
            number,
            start,
            end: length,
            items: anchored
                .items
                .iter()
                .map(|item| moved(item, 0, start))
                .collect(),
        });
    }
    Ok(Layer { text, pages })
}

/// The fields of a form that count, in the order they were handed over, each
/// with its value's white space taken from its two ends.
///
/// A widget counts where its value has more than white space in it, and the
/// first such widget of a name is the field: the buttons of one choice are one
/// answer.
fn filled(fields: Vec<FormField>) -> Vec<FormField> {
    let mut named = HashSet::new();
    let mut counted = Vec::new();
    for field in fields {
        let value = field.value.trim();
        if !value.is_empty() && !named.contains(&field.name) {
            named.insert(field.name.clone());
            counted.push(FormField {
                value: value.to_owned(),
                ..field
            });
        }
    }
    counted
}

/// Class E: the document's own text, then a line `name: value` for each
/// field, the value anchored to the field's widget.
///
/// A form's answers are in its fields and are not drawn on the page, so the
/// page's own text has the labels and none of the values.
fn folded(layer: &Layer, fields: &[FormField]) -> ExtractedText {
    let mut text = layer.text.clone();
    let mut length = Offsets::of(&layer.text).len();
    let mut items = layer.items();
    for field in fields {
        let label = format!("{}: ", field.name);
        let start = length + Offsets::of(&label).len();
        let end = start + Offsets::of(&field.value).len();
        text.push_str(&label);
        text.push_str(&field.value);
        text.push('\n');
        length = end + 1;
        items.push(PdfTextItem {
            start: wire::stated(start),
            end: wire::stated(end),
            page: field.page,
            x: field.x,
            y: field.y,
            width: field.width,
            height: field.height,
        });
    }
    extracted(text, items, ExtractionMethod::Form, PdfClass::E)
}

/// Class D: each page that is a grid written as rows, and every other page as
/// it is. `None` where no page is a grid.
fn as_rows(layer: &Layer) -> Option<ExtractedText> {
    let offsets = Offsets::of(&layer.text);
    let grids: Vec<_> = layer
        .pages
        .iter()
        .map(|page| detect_table(&page.items, &offsets))
        .collect();
    if grids.iter().all(Option::is_none) {
        return None;
    }
    let mut text = String::new();
    let mut length = 0;
    let mut items = Vec::new();
    for (page, grid) in layer.pages.iter().zip(&grids) {
        match grid {
            None => {
                // The page as it is: its stretch of the text, and its words
                // moved to where that stretch now lies.
                text.push_str(
                    offsets
                        .between(page.start, page.end)
                        .expect("a page's stretch is of the document's text"),
                );
                items.extend(
                    page.items
                        .iter()
                        .map(|item| moved(item, page.start, length)),
                );
                length += page.end - page.start;
            }
            Some(grid) => {
                let (rows, cells) = render_table(grid, page.number, length);
                length += Offsets::of(&rows).len();
                text.push_str(&rows);
                items.extend(cells);
            }
        }
    }
    Some(extracted(text, items, ExtractionMethod::Table, PdfClass::D))
}

/// A document's own text in the shape of its class: a filled form's (E), or
/// else a grid's (D), or else as it is (A).
fn shaped(layer: &Layer, fields: &[FormField]) -> ExtractedText {
    if !fields.is_empty() {
        return folded(layer, fields);
    }
    if let Some(rows) = as_rows(layer) {
        return rows;
    }
    extracted(
        layer.text.clone(),
        layer.items(),
        ExtractionMethod::PdfTextLayer,
        PdfClass::A,
    )
}

/// How well the engine read, over every word it read. `None` where it read no
/// word.
fn summary(confidences: &[f64]) -> Option<OcrConfidence> {
    if confidences.is_empty() {
        return None;
    }
    let mean = sum(confidences) / confidences.len() as f64;
    Some(OcrConfidence {
        // To a tenth, and a half of a tenth goes up.
        mean: (mean * 10.0 + 0.5).floor() / 10.0,
        low_confidence_words: confidences
            .iter()
            .filter(|confidence| **confidence < LOW_CONFIDENCE)
            .count() as u64,
        total_words: confidences.len() as u64,
    })
}

/// Whether an image is one to decode, by the size its page states for it:
/// nothing of it is decoded to find out.
fn within_budget(image: &PlacedImage) -> bool {
    image.width > 0
        && image.height > 0
        && u64::from(image.width) * u64::from(image.height) <= LARGEST_IMAGE_PIXELS
}

/// Derives a PDF's text with one reader and one engine. It keeps nothing of a
/// document it has derived.
pub struct PdfExtractor<R, E> {
    reader: R,
    engine: E,
}

impl<R: PdfReader, E: OcrEngine> PdfExtractor<R, E> {
    pub fn new(reader: R, engine: E) -> PdfExtractor<R, E> {
        PdfExtractor { reader, engine }
    }

    pub fn reader(&self) -> &R {
        &self.reader
    }

    pub fn engine(&self) -> &E {
        &self.engine
    }

    /// The text of the PDF these bytes are, with an item for each word of it;
    /// or the name it is declined by.
    ///
    /// A document over `LARGEST_PDF_BYTES` is declined before the reader is
    /// handed it. A document that opened and has a part its reader cannot
    /// read is declined as `corrupt`, as bytes that do not open are. A
    /// document that was opened is let go of whatever comes of reading it,
    /// when it is dropped. A failure of the engine is returned as it is.
    pub async fn extract(&self, content: Vec<u8>) -> Result<ExtractionOutcome, ExtractionFailed> {
        if content.len() > LARGEST_PDF_BYTES {
            return Ok(declined(ExtractionDeclinedReason::TooLarge));
        }
        let document = match self.reader.open(content).await {
            Ok(document) => document,
            Err(Unopened::Encrypted(_)) => {
                return Ok(declined(ExtractionDeclinedReason::Encrypted));
            }
            Err(Unopened::Unreadable(_)) => return Ok(declined(ExtractionDeclinedReason::Corrupt)),
        };
        match self.derive(&document).await {
            Ok(outcome) => Ok(outcome),
            Err(Stopped::Unreadable) => Ok(declined(ExtractionDeclinedReason::Corrupt)),
            Err(Stopped::Failed(failed)) => Err(failed),
        }
    }

    /// What an opened document comes to.
    async fn derive(&self, document: &R::Document) -> Result<ExtractionOutcome, Stopped> {
        let layer = layer(document).await?;
        let without_text: Vec<u64> = layer
            .pages
            .iter()
            .filter(|page| page.items.is_empty())
            .map(|page| page.number)
            .collect();

        // Class B: no page draws text, so the characters are in pixels alone.
        // Its form, if it has one, is not asked for: a form's values add to a
        // document's text, and are none of their own.
        if without_text.len() == layer.pages.len() {
            let scanned = self.read(document, &without_text).await?;
            if scanned.text.is_empty() {
                return Ok(declined(ExtractionDeclinedReason::NoTextLayer));
            }
            return Ok(ExtractionOutcome::ExtractedText(ExtractedText {
                ocr_confidence: summary(&scanned.confidences),
                ..extracted(
                    scanned.text,
                    scanned.items,
                    ExtractionMethod::Ocr,
                    PdfClass::B,
                )
            }));
        }

        let shaped = shaped(&layer, &filled(document.form_fields().await?));
        if without_text.is_empty() {
            return Ok(ExtractionOutcome::ExtractedText(shaped));
        }

        let recovered = self.read(document, &without_text).await?;
        let read_from: HashSet<u64> = recovered.items.iter().map(|item| item.page).collect();
        let unread: Vec<u64> = without_text
            .into_iter()
            .filter(|page| !read_from.contains(page))
            .collect();
        // C is said in place of A alone: a form and a grid keep their class.
        let pdf_class = match shaped.pdf_class {
            Some(PdfClass::A) => Some(PdfClass::C),
            kept => kept,
        };
        if recovered.text.is_empty() {
            return Ok(ExtractionOutcome::ExtractedText(ExtractedText {
                pdf_class,
                unread_pages: Some(unread),
                ..shaped
            }));
        }
        // What the engine read follows the document's own text, and is not put
        // between its pages: the items of the pages that have text keep their
        // offsets, and the engine's words are moved past them.
        let past = Offsets::of(&shaped.text).len();
        let mut items = shaped.items;
        items.extend(recovered.items.iter().map(|item| moved(item, 0, past)));
        Ok(ExtractionOutcome::ExtractedText(ExtractedText {
            pdf_class,
            ocr_confidence: summary(&recovered.confidences),
            unread_pages: if unread.is_empty() {
                None
            } else {
                Some(unread)
            },
            ..ExtractedText::new(
                format!("{}{}\n", shaped.text, recovered.text),
                items,
                ExtractionMethod::Ocr,
            )
        }))
    }

    /// What the engine reads of the images some pages paint: the text, with
    /// each word placed on its page.
    ///
    /// The engine is asked once for each page that has an image to read, with
    /// that page's images, and a page's pixels are let go of before the next
    /// page's are decoded. It is not asked for a page with no image. An image
    /// over the pixel budget is not decoded, and one its reader does not
    /// decode is passed over. The texts of one page's images are a line feed
    /// apart, and two pages' an empty line apart. A page nothing was read from
    /// has no item.
    async fn read(&self, document: &R::Document, pages: &[u64]) -> Result<Recovered, Stopped> {
        let mut text = String::new();
        let mut length = 0;
        let mut items = Vec::new();
        let mut confidences = Vec::new();
        let mut last = None;
        for &page in pages {
            let mut matrices: Vec<Matrix> = Vec::new();
            let mut images: Vec<Pixels> = Vec::new();
            for image in document.placed_images(page).await? {
                if !within_budget(&image) {
                    continue;
                }
                if let Some(decoded) = document.decode(page, &image).await? {
                    matrices.push(image.matrix);
                    images.push(decoded);
                }
            }
            if images.is_empty() {
                continue;
            }
            let answers = self
                .engine
                .read(&images)
                .await
                .map_err(ExtractionFailed::Engine)?;
            if answers.len() != images.len() {
                return Err(ExtractionFailed::Answers {
                    images: images.len(),
                    answers: answers.len(),
                }
                .into());
            }
            for ((matrix, pixels), answer) in matrices.iter().zip(&images).zip(&answers) {
                let found = assemble(answer);
                if found.text.trim().is_empty() {
                    continue;
                }
                if let Some(before) = last {
                    let between = if before == page { "\n" } else { "\n\n" };
                    text.push_str(between);
                    length += Offsets::of(between).len();
                }
                items.extend(place(
                    &found.words,
                    pixels.width(),
                    pixels.height(),
                    matrix,
                    page,
                    length,
                ));
                confidences.extend(found.words.iter().map(|word| word.confidence));
                length += Offsets::of(&found.text).len();
                text.push_str(&found.text);
                last = Some(page);
            }
        }
        Ok(Recovered {
            text,
            items,
            confidences,
        })
    }
}
