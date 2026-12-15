//! PDFium's one thread: see the crate's documentation.

use crate::Unmade;
use crate::calls::{self, Opened};
use pdfium_render::prelude::{
    Pdfium, PdfiumLibraryBindings, PdfiumLibraryBindingsAccessor, PdfiumLibraryConfig,
};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use tokio::sync::oneshot;

/// A piece of work for PDFium's thread.
pub(crate) type Work = Box<dyn FnOnce(&mut Library) + Send>;

/// What PDFium's thread holds: PDFium's calls, and every document open, by
/// the number its caller holds.
pub(crate) struct Library {
    pdfium: &'static dyn PdfiumLibraryBindings,
    documents: HashMap<u64, Opened>,
    opened: u64,
}

impl Library {
    pub(crate) fn pdfium(&self) -> &'static dyn PdfiumLibraryBindings {
        self.pdfium
    }

    /// Open a document, keep it, and answer the number it is kept by and how
    /// many pages it has.
    pub(crate) fn open(
        &mut self,
        content: Vec<u8>,
    ) -> Result<(u64, u64), xynolog_smelter_extraction::pdf_reader::Unopened> {
        let document = calls::open(self.pdfium, content)?;
        let pages = document.pages();
        self.opened += 1;
        self.documents.insert(self.opened, document);
        Ok((self.opened, pages))
    }

    /// A document that is open. Only the holder of a document's number sends
    /// work for it, and it is closed only once that holder is dropped, after
    /// every piece of work it sent: so it is here.
    pub(crate) fn document(&self, id: u64) -> &Opened {
        self.documents
            .get(&id)
            .unwrap_or_else(|| panic!("document {id} is asked of after it was closed"))
    }

    /// Close a document. Dropping it closes it.
    pub(crate) fn close(&mut self, id: u64) {
        self.documents.remove(&id);
    }
}

static THREAD: OnceLock<Result<Sender<Work>, Unmade>> = OnceLock::new();

/// The way to send work to PDFium's thread, which is started, and binds
/// PDFium, the first time this is asked. A thread that could not bind PDFium
/// is never started again: every later ask answers why.
pub(crate) fn started() -> Result<&'static Sender<Work>, Unmade> {
    THREAD.get_or_init(start).as_ref().map_err(Clone::clone)
}

fn start() -> Result<Sender<Work>, Unmade> {
    let (sender, received) = mpsc::channel::<Work>();
    let (bound, binding) = mpsc::sync_channel::<Result<(), Unmade>>(1);
    std::thread::Builder::new()
        .name("pdfium".to_owned())
        .spawn(move || {
            let bindings = match Pdfium::bind_to_statically_linked_library() {
                Ok(bindings) => bindings,
                Err(error) => {
                    let _ = bound.send(Err(Unmade(format!("PDFium was not bound: {error:?}"))));
                    return;
                }
            };
            // Initialises PDFium, which lasts as long as this does: as long as
            // the thread, which is as long as the process.
            let pdfium = Pdfium::new_with_config(bindings, PdfiumLibraryConfig::new());
            let mut library = Library {
                pdfium: pdfium.bindings(),
                documents: HashMap::new(),
                opened: 0,
            };
            let _ = bound.send(Ok(()));
            for work in received {
                work(&mut library);
            }
        })
        .map_err(|error| Unmade(format!("PDFium's thread was not started: {error}")))?;
    binding
        .recv()
        .map_err(|_| Unmade("PDFium's thread ended before it bound PDFium".to_owned()))??;
    Ok(sender)
}

/// Do one piece of work on PDFium's thread, after every piece sent before it,
/// and wait for its answer. A caller who stops waiting leaves the work to be
/// done, and its answer is dropped there.
pub(crate) async fn ask<T: Send + 'static>(
    thread: &'static Sender<Work>,
    work: impl FnOnce(&mut Library) -> T + Send + 'static,
) -> T {
    let (answer, answered) = oneshot::channel();
    thread
        .send(Box::new(move |library: &mut Library| {
            let _ = answer.send(work(library));
        }))
        .expect("PDFium's thread takes work for as long as the process runs");
    answered
        .await
        .expect("PDFium's thread answers every piece of work it takes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PdfiumReader;
    use std::future::Future;
    use std::path::Path;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};
    use xynolog::protocol_data::smelter_extraction_cases;
    use xynolog_smelter_extraction::pdf_reader::PdfReader;

    /// A document of one page, from the fixtures of the extraction table.
    fn fixture() -> Vec<u8> {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
        let table =
            smelter_extraction_cases(&protocol).expect("the extraction table is read as its type");
        std::fs::read(protocol.join(table.fixtures).join("single-line.pdf"))
            .expect("the fixture reads")
    }

    /// How many documents PDFium's thread holds open. This is the one test of
    /// this crate's own that opens a document, so no other changes the count.
    async fn open_now(reader: &PdfiumReader) -> usize {
        ask(reader.thread, |library| library.documents.len()).await
    }

    #[tokio::test]
    async fn a_document_is_closed_once_it_is_dropped_and_so_is_one_opened_for_nobody() {
        let reader = PdfiumReader::new().expect("the PDFium reader is made");
        let document = reader.open(fixture()).await.expect("the fixture opens");
        assert_eq!(open_now(&reader).await, 1);
        // The drop sends the closing, and returns at once: whatever is asked
        // of the thread after it is done after the closing is.
        drop(document);
        assert_eq!(open_now(&reader).await, 0);

        // A caller who stops waiting once the thread was sent the opening. The
        // thread is held until then, so the opening is still to be done.
        let (release, gate) = mpsc::channel::<()>();
        reader
            .thread
            .send(Box::new(move |_| {
                let _ = gate.recv();
            }))
            .expect("PDFium's thread takes work");
        {
            let mut opening = pin!(reader.open(fixture()));
            let mut context = Context::from_waker(Waker::noop());
            assert!(matches!(opening.as_mut().poll(&mut context), Poll::Pending));
        }
        release.send(()).expect("the thread waits at the gate");
        // The thread opens the document, finds nobody to hand it to, and drops
        // it there: which sends the closing behind whatever was sent before.
        // So the first count may still find it open, and the second does not.
        open_now(&reader).await;
        assert_eq!(open_now(&reader).await, 0);
    }
}
