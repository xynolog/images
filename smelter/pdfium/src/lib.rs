//! The Smelter's PDF reader: PDFium, the reader Chrome has, through
//! pdfium-render's raw bindings and nothing else of that crate.
//!
//! **One thread.** PDFium is not safe on more than one thread, not even for
//! two documents. Every call into it, of every document of every reader, is
//! made on one thread this crate starts the first time a reader is made, and
//! which lives as long as the process: it binds PDFium, then takes the work
//! it is sent, one piece at a time, in the order it was sent. Nothing of
//! PDFium's leaves that thread. A document's handle, its form's and the
//! bytes PDFium reads it from are kept there, under a number; what a caller
//! holds is that number, and the way to send work to the thread. A page, a
//! text page, an annotation and a bitmap are made and let go of within the
//! one piece of work that asks for them.
//!
//! **Letting go.** A document is closed when what the caller holds of it is
//! dropped: the drop sends the thread the work of closing it, and neither
//! waits for that nor fails. A document that is opened for a caller who has
//! stopped waiting is closed the same way, since what the caller would have
//! held is made on the thread and dropped there when nobody takes it.
//!
//! **What is handed over** is what `xynolog_smelter_extraction::pdf_reader`
//! asks, read as tests/python-reader.json records it, number for number:
//!
//! - A run is a word, and a word ends where PDFium judges it to: at white
//!   space (Unicode's White_Space property), a NUL or a line end of its own
//!   text of the page. Its place is its baseline's: from the origin of its
//!   first glyph to where the advance of its last one ends, and as high as
//!   its font's size, scaled by its text matrix.
//! - PDFium joins a word hyphenated over a line end, and leaves a mark
//!   (U+0002) where the hyphen was. The mark is handed over as the hyphen the
//!   page draws, and ends its run and its line.
//! - PDFium counts characters in UTF-16. A character outside the basic plane
//!   is two of its, and is put back together. Half of one with no other half,
//!   and a code that is no character, are U+FFFD.
//! - A form's widgets are read in the order of the pages, each with its
//!   field's whole name and its value as it is. The form is started when the
//!   document is opened, before any page is loaded: a widget's value reads
//!   empty otherwise.
//! - A page's images are the image objects it paints, and those of the forms
//!   it paints, to a depth of 15. An image inside a form is handed over with
//!   its own matrix, which places it in its form and not on the page.
//! - An image is decoded as PDFium holds it, and neither its mask nor its
//!   matrix is applied. PDFium's bitmap is grey (one byte for a pixel), or
//!   blue, green and red (three), or those and a fourth byte (four), each row
//!   from the top and as many bytes long as the bitmap's stride. It is handed
//!   over as red, green and blue with no bytes between rows: a grey is the
//!   same in all three, and a fourth byte is left out, so an alpha is not
//!   applied.
//!
//! **The stamp** is the version in the `VERSION` file of the archive the
//! PDFium this process is linked against was unpacked from, and the version
//! of pdfium-render: see `stamp`.
//!
//! The calls into PDFium are this crate's only unsafe code, and the Smelter's:
//! every one is in `calls`.

#![deny(unsafe_code)]

mod calls;
mod headers;
mod stamp;
mod thread;

use std::fmt;
use std::os::raw::c_int;
use std::sync::mpsc::Sender;
use xynolog_smelter_extraction::pdf_reader::{
    FormField, PdfDocument, PdfReader, PdfUnreadable, Pixels, PlacedImage, Run, Unopened,
};

use thread::{Library, Work, ask};

/// Why no reader was made: PDFium could not be bound, or what is installed
/// does not say which PDFium it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmade(pub String);

impl fmt::Display for Unmade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unmade {}

/// Reads PDFs with PDFium. See the crate's documentation.
///
/// Every reader asks the one PDFium of the process, on its one thread: a
/// reader holds nothing of its own but its stamp.
pub struct PdfiumReader {
    stamp: String,
    thread: &'static Sender<Work>,
}

impl PdfiumReader {
    /// A reader of the PDFium this process is linked against. The first one
    /// made starts PDFium's thread, and binds PDFium there.
    pub fn new() -> Result<PdfiumReader, Unmade> {
        let thread = thread::started()?;
        // After PDFium is bound, so that its library is certainly mapped.
        let stamp = stamp::installed()?;
        Ok(PdfiumReader { stamp, thread })
    }
}

impl PdfReader for PdfiumReader {
    type Document = PdfiumDocument;

    fn stamp(&self) -> &str {
        &self.stamp
    }

    async fn open(&self, content: Vec<u8>) -> Result<PdfiumDocument, Unopened> {
        let thread = self.thread;
        ask(thread, move |library| {
            library
                .open(content)
                .map(|(id, pages)| PdfiumDocument { id, pages, thread })
        })
        .await
    }
}

/// A document PDFium has open, on its thread. Each call is one piece of work
/// there. It is closed when this is dropped.
pub struct PdfiumDocument {
    id: u64,
    pages: u64,
    thread: &'static Sender<Work>,
}

impl PdfiumDocument {
    /// Where PDFium counts a page, which is from 0. A page the document does
    /// not have is a caller's mistake, as an index past a slice's end is.
    fn index(&self, page: u64) -> c_int {
        if !(1..=self.pages).contains(&page) {
            panic!("the document has no page {page}");
        }
        c_int::try_from(page - 1).expect("PDFium counts no more pages than a c_int holds")
    }

    /// Do one piece of work with the document on PDFium's thread, and wait for
    /// it.
    async fn asked<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Library, &calls::Opened) -> T + Send + 'static,
    ) -> T {
        let id = self.id;
        ask(self.thread, move |library| {
            work(library, library.document(id))
        })
        .await
    }
}

impl Drop for PdfiumDocument {
    fn drop(&mut self) {
        let id = self.id;
        // A thread that is gone took every document with it: there is
        // nothing left to close.
        let _ = self.thread.send(Box::new(move |library| library.close(id)));
    }
}

impl PdfDocument for PdfiumDocument {
    fn page_count(&self) -> u64 {
        self.pages
    }

    async fn runs(&self, page: u64) -> Result<Vec<Run>, PdfUnreadable> {
        let index = self.index(page);
        self.asked(move |library, document| calls::runs(library.pdfium(), document, index))
            .await
    }

    async fn form_fields(&self) -> Result<Vec<FormField>, PdfUnreadable> {
        self.asked(|library, document| calls::fields(library.pdfium(), document))
            .await
    }

    async fn placed_images(&self, page: u64) -> Result<Vec<PlacedImage>, PdfUnreadable> {
        let index = self.index(page);
        self.asked(move |library, document| calls::placed(library.pdfium(), document, index))
            .await
    }

    async fn decode(
        &self,
        page: u64,
        image: &PlacedImage,
    ) -> Result<Option<Pixels>, PdfUnreadable> {
        let index = self.index(page);
        let at = image.index;
        self.asked(move |library, document| calls::decoded(library.pdfium(), document, index, at))
            .await
    }
}
