//! The Smelter's OCR engine: the `tesseract` program. Not run yet.

#![forbid(unsafe_code)]

use xynolog_smelter_extraction::ocr_engine::{OcrEngine, OcrFailed, OcrRead};
use xynolog_smelter_extraction::pdf_reader::Pixels;

/// Reads images with the `tesseract` program.
pub struct TesseractEngine {
    stamp: String,
}

impl TesseractEngine {
    pub async fn new() -> Result<TesseractEngine, OcrFailed> {
        Ok(TesseractEngine {
            stamp: String::new(),
        })
    }
}

impl OcrEngine for TesseractEngine {
    fn stamp(&self) -> &str {
        &self.stamp
    }

    async fn read(&self, _images: &[Pixels]) -> Result<Vec<OcrRead>, OcrFailed> {
        Err(OcrFailed("no image is read yet".to_owned()))
    }
}
