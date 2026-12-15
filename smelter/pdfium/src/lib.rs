//! The Smelter's PDF reader: PDFium. Not read yet.

use xynolog_smelter_extraction::pdf_reader::{
    FormField, PdfDocument, PdfReader, PdfUnreadable, Pixels, PlacedImage, Run, Unopened,
};

/// Reads PDFs with PDFium.
pub struct PdfiumReader {
    stamp: String,
}

/// Why no reader was made.
#[derive(Debug)]
pub struct Unmade(pub String);

impl PdfiumReader {
    pub fn new() -> Result<PdfiumReader, Unmade> {
        Ok(PdfiumReader {
            stamp: String::new(),
        })
    }
}

/// A document PDFium has open.
pub struct PdfiumDocument;

impl PdfDocument for PdfiumDocument {
    fn page_count(&self) -> u64 {
        0
    }

    async fn runs(&self, _page: u64) -> Result<Vec<Run>, PdfUnreadable> {
        Ok(Vec::new())
    }

    async fn form_fields(&self) -> Result<Vec<FormField>, PdfUnreadable> {
        Ok(Vec::new())
    }

    async fn placed_images(&self, _page: u64) -> Result<Vec<PlacedImage>, PdfUnreadable> {
        Ok(Vec::new())
    }

    async fn decode(
        &self,
        _page: u64,
        _image: &PlacedImage,
    ) -> Result<Option<Pixels>, PdfUnreadable> {
        Ok(None)
    }
}

impl PdfReader for PdfiumReader {
    type Document = PdfiumDocument;

    fn stamp(&self) -> &str {
        &self.stamp
    }

    async fn open(&self, _content: Vec<u8>) -> Result<PdfiumDocument, Unopened> {
        Err(Unopened::Unreadable(PdfUnreadable(
            "no PDF is read yet".to_owned(),
        )))
    }
}
