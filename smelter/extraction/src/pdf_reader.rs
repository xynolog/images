//! What reads a PDF, as the Smelter asks it: what is in the document, and
//! nothing worked out from it.
//!
//! A reader hands over the words drawn on each page and where each is, a
//! filled form's fields, and the images placed on a page with their pixels.
//! Which class a document is, what its text is, a table's rows, a form's lines
//! and where a word read from pixels is on its page are the Smelter's own,
//! written once, whatever reads the file. So a second reader can differ from
//! the first only in where it judges a word to end.
//!
//! Places and sizes are in PDF points, measured from the bottom left of the
//! page, with y upward. Pages are counted from 1.
//!
//! No type of a reader's library appears here.

use std::fmt;
use std::future::Future;

/// A PDF matrix: it takes the point `(x, y)` to `(a*x + c*y + e, b*x + d*y + f)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Matrix {
    /// Where the matrix takes the point `(x, y)`.
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }
}

/// The document asks for a password, and is not read without one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfEncrypted(pub String);

/// The bytes are no PDF a reader can open, or a part of the document that was
/// asked for cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfUnreadable(pub String);

/// Why a reader did not open a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unopened {
    Encrypted(PdfEncrypted),
    Unreadable(PdfUnreadable),
}

/// One word drawn on a page, as the reader finds it. Where a word ends is the
/// reader's judgement, and is not remade.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub text: String,
    /// Where its baseline begins: the origin of its first glyph.
    pub x: f64,
    /// Its baseline.
    pub y: f64,
    /// Along the baseline, from the first glyph's origin to where the last
    /// glyph's advance ends.
    pub width: f64,
    /// The size of its font, as the page shows it.
    pub height: f64,
    /// Whether a line of the page ends after it.
    pub ends_line: bool,
}

/// One field of a form, with the value it was filled with and the rectangle of
/// its widget.
#[derive(Debug, Clone, PartialEq)]
pub struct FormField {
    /// The field's whole name, with its parents' (`policy.holder.name`).
    pub name: String,
    pub value: String,
    pub page: u64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// An image a page paints, before anything of it is decoded: how large it is,
/// and where the page puts it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedImage {
    /// Which of the page's images it is, in the order the page paints them,
    /// counted from 0.
    pub index: usize,
    /// In pixels.
    pub width: u32,
    pub height: u32,
    /// Takes the image's unit square onto the page: its bottom left corner to
    /// `(e, f)`.
    pub matrix: Matrix,
}

/// An image decoded: three bytes for each pixel, red, green and blue, the top
/// row first and each row from the left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

/// Bytes that are not three for each pixel of an image's width and height.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotPixels {
    pub width: u32,
    pub height: u32,
    pub given: usize,
}

impl fmt::Display for NotPixels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (width, height) = (u64::from(self.width), u64::from(self.height));
        write!(
            f,
            "an image of {width} by {height} pixels is {} bytes, and {} were given",
            u128::from(width * height) * 3,
            self.given
        )
    }
}

impl std::error::Error for NotPixels {}

impl Pixels {
    /// The pixels of an image `width` by `height`, refused unless `rgb` is
    /// three bytes for each of them.
    pub fn new(width: u32, height: u32, rgb: Vec<u8>) -> Result<Pixels, NotPixels> {
        let wanted = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(3));
        if wanted != u64::try_from(rgb.len()).ok() {
            return Err(NotPixels {
                width,
                height,
                given: rgb.len(),
            });
        }
        Ok(Pixels { width, height, rgb })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }
}

/// A PDF that was opened. Every document a reader opens has these members and
/// no others.
///
/// A document that opened may still have a page its reader cannot read.
/// Whatever is asked of such a page is `PdfUnreadable`, as bytes that do not
/// open are.
///
/// A document is let go of when it is dropped, whatever came of reading it:
/// once read, once declined, and when a derivation is dropped half done. So
/// its drop neither waits nor fails.
pub trait PdfDocument: Send + Sync {
    fn page_count(&self) -> u64;

    /// The words drawn on a page, in the order they are read. None for a page
    /// that draws no text.
    fn runs(&self, page: u64) -> impl Future<Output = Result<Vec<Run>, PdfUnreadable>> + Send;

    /// Every widget of the document's form, in the order of the pages. None
    /// for a document with no form.
    ///
    /// A field with no value is handed over with an empty one: which fields
    /// count is not the reader's to say.
    fn form_fields(&self) -> impl Future<Output = Result<Vec<FormField>, PdfUnreadable>> + Send;

    /// The images a page paints, in the order it paints them. Nothing is
    /// decoded, so a caller can refuse one by its size first.
    fn placed_images(
        &self,
        page: u64,
    ) -> impl Future<Output = Result<Vec<PlacedImage>, PdfUnreadable>> + Send;

    /// One of a page's images as pixels. `None` for an image of a kind the
    /// reader does not decode.
    fn decode(
        &self,
        page: u64,
        image: &PlacedImage,
    ) -> impl Future<Output = Result<Option<Pixels>, PdfUnreadable>> + Send;
}

/// What reads PDFs. Every reader has these members and no others.
pub trait PdfReader: Send + Sync {
    type Document: PdfDocument;

    /// The reader's name and its version, as the anchored-text store's stamp
    /// states them.
    ///
    /// Read from what is installed when the reader is made, and never written
    /// by hand: a reader that is upgraded reads differently, and what it read
    /// before is then no longer taken.
    fn stamp(&self) -> &str;

    /// Open a document: `Encrypted` for one that asks for a password, and
    /// `Unreadable` for bytes that are no PDF.
    fn open(
        &self,
        content: Vec<u8>,
    ) -> impl Future<Output = Result<Self::Document, Unopened>> + Send;
}
