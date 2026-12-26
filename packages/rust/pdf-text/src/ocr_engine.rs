//! What reads the characters in an image, as the Smelter asks it: the words
//! it found, and where in the image each is.
//!
//! An engine hands over what it read as paragraphs of lines of words, each
//! word with its rectangle and how sure the engine was of it, and each line
//! with its rectangle. The text of a page, where a word is on the page and
//! which words count are the Smelter's own.
//!
//! Rectangles are in the image's own pixels, measured from its top left
//! corner, with y downward.
//!
//! No type of an engine's library appears here, and no engine reaches the
//! network: its language data is installed with it.

use crate::pdf_reader::Pixels;
use std::fmt;
use std::future::Future;

/// A rectangle of an image, from its left and top edges to its right and
/// bottom ones.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

/// One word an engine read.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrWord {
    pub text: String,
    /// How sure the engine was of it, from 0 to 100.
    pub confidence: f64,
    pub rect: Rect,
}

/// One line of words, in the order they are read, and the rectangle of the
/// line as a whole.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub rect: Rect,
    pub words: Vec<OcrWord>,
}

/// The lines of one paragraph, from the top.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrParagraph {
    pub lines: Vec<OcrLine>,
}

/// What an engine read of one image: its paragraphs, in the order they are
/// read. None for an image with nothing legible in it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OcrRead {
    pub paragraphs: Vec<OcrParagraph>,
}

/// The engine failed, and said this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrFailed(pub String);

impl fmt::Display for OcrFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OcrFailed {}

/// What reads images. Every engine has these members and no others.
pub trait OcrEngine: Send + Sync {
    /// The engine's name and version, and its language data's, as the
    /// anchored-text store's stamp states them.
    ///
    /// Read from what is installed when the engine is made, and never written
    /// by hand: another engine, or other language data, reads other text out
    /// of the same pixels.
    fn stamp(&self) -> &str;

    /// What is read of each image, one answer for each, in the order of the
    /// images.
    fn read(
        &self,
        images: &[Pixels],
    ) -> impl Future<Output = Result<Vec<OcrRead>, OcrFailed>> + Send;
}
