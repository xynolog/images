//! A reader and an engine that read nothing: each answers what a test said,
//! and keeps what it was asked. For tests.
//!
//! Each is the second implementation of its trait, and what the Smelter's own
//! rules are tested on: a class, a table, a form, where a word read from
//! pixels lands. What the real reader and the real engine make of a real file
//! is held by their own tests.

use crate::ocr_engine::{OcrEngine, OcrFailed, OcrRead};
use crate::pdf_reader::{
    FormField, Matrix, PdfDocument, PdfReader, PdfUnreadable, Pixels, PlacedImage, Run, Unopened,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// An image a scripted page paints. `pixels` is what it decodes to, and `None`
/// for one the reader does not decode.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptedImage {
    pub width: u32,
    pub height: u32,
    pub matrix: Matrix,
    pub pixels: Option<Pixels>,
}

/// One page of a scripted document: the words drawn on it and the images it
/// paints.
///
/// A page stated `unreadable` is one its reader cannot read: whatever is asked
/// of it is `PdfUnreadable`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptedPage {
    pub runs: Vec<Run>,
    pub images: Vec<ScriptedImage>,
    pub unreadable: bool,
}

/// A document as a test states it: its pages from the first, and its form's
/// fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptedDocument {
    pub pages: Vec<ScriptedPage>,
    pub fields: Vec<FormField>,
}

/// What a reader and the documents it opened were asked.
#[derive(Default)]
struct Asked {
    opened: Vec<Vec<u8>>,
    closed: Vec<ScriptedDocument>,
    decoded: Vec<(u64, usize)>,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .expect("no test panicked while it held what was asked")
}

/// A scripted document that was opened. It is let go of when it is dropped,
/// and the reader then counts it among those closed.
pub struct ScriptedOpened {
    document: ScriptedDocument,
    asked: Arc<Mutex<Asked>>,
}

impl ScriptedOpened {
    fn page(&self, page: u64) -> Result<&ScriptedPage, PdfUnreadable> {
        let stated = usize::try_from(page)
            .ok()
            .and_then(|page| page.checked_sub(1))
            .and_then(|index| self.document.pages.get(index))
            .unwrap_or_else(|| panic!("the document has no page {page}"));
        if stated.unreadable {
            return Err(PdfUnreadable(format!(
                "page {page} is one no reader can read"
            )));
        }
        Ok(stated)
    }
}

impl Drop for ScriptedOpened {
    fn drop(&mut self) {
        held(&self.asked).closed.push(self.document.clone());
    }
}

impl PdfDocument for ScriptedOpened {
    fn page_count(&self) -> u64 {
        self.document.pages.len() as u64
    }

    async fn runs(&self, page: u64) -> Result<Vec<Run>, PdfUnreadable> {
        Ok(self.page(page)?.runs.clone())
    }

    async fn form_fields(&self) -> Result<Vec<FormField>, PdfUnreadable> {
        Ok(self.document.fields.clone())
    }

    async fn placed_images(&self, page: u64) -> Result<Vec<PlacedImage>, PdfUnreadable> {
        Ok(self
            .page(page)?
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| PlacedImage {
                index,
                width: image.width,
                height: image.height,
                matrix: image.matrix,
            })
            .collect())
    }

    async fn decode(
        &self,
        page: u64,
        image: &PlacedImage,
    ) -> Result<Option<Pixels>, PdfUnreadable> {
        held(&self.asked).decoded.push((page, image.index));
        Ok(self.page(page)?.images[image.index].pixels.clone())
    }
}

/// Opens the documents a test stated, by their bytes. Bytes it was told
/// nothing of are unreadable.
///
/// `documents` gives, for some bytes, the document they are, or why opening
/// them fails. `opened` is the bytes of every document asked for, in order;
/// `closed` every document that was let go of; and `decoded` every image that
/// was decoded, as its page and its place among the page's images.
pub struct ScriptedPdfReader {
    stamp: String,
    documents: HashMap<Vec<u8>, Result<ScriptedDocument, Unopened>>,
    asked: Arc<Mutex<Asked>>,
}

impl ScriptedPdfReader {
    pub fn new(
        stamp: impl Into<String>,
        documents: impl IntoIterator<Item = (Vec<u8>, Result<ScriptedDocument, Unopened>)>,
    ) -> ScriptedPdfReader {
        ScriptedPdfReader {
            stamp: stamp.into(),
            documents: documents.into_iter().collect(),
            asked: Arc::default(),
        }
    }

    pub fn opened(&self) -> Vec<Vec<u8>> {
        held(&self.asked).opened.clone()
    }

    pub fn closed(&self) -> Vec<ScriptedDocument> {
        held(&self.asked).closed.clone()
    }

    pub fn decoded(&self) -> Vec<(u64, usize)> {
        held(&self.asked).decoded.clone()
    }
}

impl PdfReader for ScriptedPdfReader {
    type Document = ScriptedOpened;

    fn stamp(&self) -> &str {
        &self.stamp
    }

    async fn open(&self, content: Vec<u8>) -> Result<ScriptedOpened, Unopened> {
        let stated = self.documents.get(&content).cloned();
        held(&self.asked).opened.push(content);
        match stated {
            None => Err(Unopened::Unreadable(PdfUnreadable(
                "bytes no test said anything of".to_owned(),
            ))),
            Some(Ok(document)) => Ok(ScriptedOpened {
                document,
                asked: Arc::clone(&self.asked),
            }),
            Some(Err(unopened)) => Err(unopened),
        }
    }
}

/// Reads of each image what a test stated for its pixels, and nothing of any
/// other image.
///
/// `reads` gives, for the bytes of some images' pixels, what is read of them.
/// `asked` is the images of every call, in order: an engine is asked once for
/// each page it is to read, and a test can hold that.
pub struct ScriptedOcrEngine {
    stamp: String,
    reads: HashMap<Vec<u8>, OcrRead>,
    asked: Mutex<Vec<Vec<Pixels>>>,
}

impl ScriptedOcrEngine {
    pub fn new(
        stamp: impl Into<String>,
        reads: impl IntoIterator<Item = (Vec<u8>, OcrRead)>,
    ) -> ScriptedOcrEngine {
        ScriptedOcrEngine {
            stamp: stamp.into(),
            reads: reads.into_iter().collect(),
            asked: Mutex::default(),
        }
    }

    pub fn asked(&self) -> Vec<Vec<Pixels>> {
        held(&self.asked).clone()
    }
}

impl OcrEngine for ScriptedOcrEngine {
    fn stamp(&self) -> &str {
        &self.stamp
    }

    async fn read(&self, images: &[Pixels]) -> Result<Vec<OcrRead>, OcrFailed> {
        held(&self.asked).push(images.to_vec());
        Ok(images
            .iter()
            .map(|image| self.reads.get(image.rgb()).cloned().unwrap_or_default())
            .collect())
    }
}
