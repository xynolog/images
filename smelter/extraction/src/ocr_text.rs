//! The text of an image an engine read, and where each word of it is on the
//! page.
//!
//! An engine hands over paragraphs of lines of words. The text is put
//! together here, word by word, and each word's offsets are written down as
//! the word is written. So the stretch a word's offsets select is that word by
//! how the text was made, and not by looking for the word in it afterwards.
//! The words of a line are a space apart, a line ends in a line feed, and an
//! empty line is between two paragraphs.
//!
//! A word's rectangle is in the image's pixels, from the image's top left
//! corner. Where the word is on the page is where the matrix that placed the
//! image takes the corners of its rectangle.

use crate::floats::least;
use crate::ocr_engine::{OcrRead, Rect};
use crate::pdf_reader::Matrix;
use crate::wire;
use xynolog::text_offsets::Offsets;
use xynolog::types::PdfTextItem;

/// One word of an image's text: which stretch of the text it is, where it is
/// in the image, and how sure the engine was of it.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadWord {
    pub text: String,
    pub start: usize,
    pub end: usize,
    /// Across, the word's own extent. Up and down, its line's: `assemble`
    /// says why.
    pub rect: Rect,
    pub confidence: f64,
}

/// What was read of one image: its text, and the words of the text in their
/// order.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageText {
    pub text: String,
    pub words: Vec<ReadWord>,
}

/// The text of one image, and each word of it with the stretch of the text it
/// is.
///
/// A word of white space alone is no word. White space, Unicode's White_Space
/// property, is taken from a word's two ends, and from the end of the text;
/// nothing is taken from the text's start, so no offset moves.
///
/// A word's rectangle hugs its glyphs, so a word with a descender reaches
/// lower than its neighbours. The items of one line are known for one line by
/// their `y`, which words drawn as text share, being on one baseline. So a
/// word read from pixels takes its line's top and bottom, and only its left
/// and right are its own.
pub fn assemble(read: &OcrRead) -> ImageText {
    let mut text = String::new();
    let mut length = 0;
    let mut words = Vec::new();
    for paragraph in &read.paragraphs {
        for line in &paragraph.lines {
            let mut wrote = false;
            for word in &line.words {
                let value = word.text.trim();
                if value.is_empty() {
                    continue;
                }
                if wrote {
                    text.push(' ');
                    length += 1;
                }
                let start = length;
                text.push_str(value);
                length += Offsets::of(value).len();
                words.push(ReadWord {
                    text: value.to_owned(),
                    start,
                    end: length,
                    rect: Rect {
                        x0: word.rect.x0,
                        y0: line.rect.y0,
                        x1: word.rect.x1,
                        y1: line.rect.y1,
                    },
                    confidence: word.confidence,
                });
                wrote = true;
            }
            if wrote {
                text.push('\n');
                length += 1;
            }
        }
        text.push('\n');
        length += 1;
    }
    text.truncate(text.trim_end().len());
    ImageText { text, words }
}

/// An item for each word of an image's text: the word's place on its page, in
/// PDF points, and its stretch of the document's text.
///
/// `width` and `height` are the image's, in the pixels the engine read, and
/// `matrix` is the one that placed the image on the page. `offset` is where
/// the image's text begins in the document's.
///
/// A pixel is taken to the image's unit square, whose y runs up where a
/// pixel's runs down, and from there to the page by the matrix. Two opposite
/// corners of a word's rectangle are taken, and the item is the rectangle
/// between them: a placement that mirrors or turns the image puts either
/// corner first. Nothing is placed for an image of no width or no height.
pub fn place(
    words: &[ReadWord],
    width: u32,
    height: u32,
    matrix: &Matrix,
    page: u64,
    offset: usize,
) -> Vec<PdfTextItem> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let (width, height) = (f64::from(width), f64::from(height));
    words
        .iter()
        .map(|word| {
            let (ax, ay) = matrix.apply(word.rect.x0 / width, 1.0 - word.rect.y0 / height);
            let (bx, by) = matrix.apply(word.rect.x1 / width, 1.0 - word.rect.y1 / height);
            PdfTextItem {
                start: wire::stated(word.start + offset),
                end: wire::stated(word.end + offset),
                page,
                x: least([ax, bx]),
                y: least([ay, by]),
                width: f64::abs(bx - ax),
                height: f64::abs(by - ay),
            }
        })
        .collect()
}
