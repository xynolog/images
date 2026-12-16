//! What PDFium is asked, call by call: this crate's only unsafe code. Every
//! function here runs on PDFium's thread.
//!
//! Each handle PDFium makes is let go of by the value that holds it, when it
//! is dropped: a document by `Opened`, a page by `Page`, a text page by
//! `TextPage`, an annotation by `Annotation` and a bitmap by `Bitmap`. So
//! whatever a call fails at, nothing is left open but the document.
//!
//! A call that answers that it could not is a part of the document PDFium
//! cannot read: `PdfUnreadable`, saying which.

#![allow(unsafe_code)]

use crate::headers::{FORMTYPE_NONE, FPDF_ANNOT_WIDGET, FPDF_ERR_PASSWORD, bitmap_channels};
use pdfium_render::prelude::{
    FPDF_ANNOTATION, FPDF_BITMAP, FPDF_DOCUMENT, FPDF_FORMFILLINFO, FPDF_FORMHANDLE, FPDF_PAGE,
    FPDF_PAGEOBJ_FORM, FPDF_PAGEOBJ_IMAGE, FPDF_PAGEOBJ_UNKNOWN, FPDF_PAGEOBJECT, FPDF_TEXTPAGE,
    FPDF_WCHAR, FS_MATRIX, FS_RECTF, PdfiumLibraryBindings,
};
use std::os::raw::{c_int, c_uint, c_ulong};
use std::ptr::null_mut;
use xynolog_smelter_extraction::pdf_reader::{
    FormField, Matrix, PdfEncrypted, PdfUnreadable, Pixels, PlacedImage, Run, Unopened,
};

type Pdfium = dyn PdfiumLibraryBindings;

/// PDFium's mark for a hyphen that ends a line.
const LINE_END_HYPHEN: char = '\u{2}';

/// How deep a form painted inside a form is looked into for images: the depth
/// every anchored text already stored was derived at
/// (tests/python-reader.json).
const DEEPEST_FORM: u32 = 15;

fn unreadable<T>(what: impl Into<String>) -> Result<T, PdfUnreadable> {
    Err(PdfUnreadable(what.into()))
}

/// Hold PDFium to having answered: `PdfUnreadable` where it says that it could
/// not.
fn answered(could: c_int, what: &str) -> Result<(), PdfUnreadable> {
    if could == 0 {
        return unreadable(format!("PDFium did not answer {what}"));
    }
    Ok(())
}

// ── The document ──────────────────────────────────────────────────────

/// A document PDFium has open, with its form started where it has one, and
/// the bytes PDFium reads it from, which it borrows until it is closed.
pub(crate) struct Opened {
    pdfium: &'static Pdfium,
    raw: FPDF_DOCUMENT,
    /// Null for a document with no form.
    form: FPDF_FORMHANDLE,
    pages: c_int,
    /// What the form was started with, which PDFium keeps a pointer to until
    /// the form is ended.
    _form_info: Option<Box<FPDF_FORMFILLINFO>>,
    _content: Vec<u8>,
}

impl Opened {
    pub(crate) fn pages(&self) -> u64 {
        u64::try_from(self.pages).expect("an opened document has a page")
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: the form and the document are this value's, made by
        // PDFium, open, and let go of here alone, the form first.
        unsafe {
            if !self.form.is_null() {
                self.pdfium.FPDFDOC_ExitFormFillEnvironment(self.form);
            }
            self.pdfium.FPDF_CloseDocument(self.raw);
        }
    }
}

/// A document opened from its bytes, with its form started. A document with
/// no page counts as one that does not open, as tests/python-reader.json
/// records it.
pub(crate) fn open(pdfium: &'static Pdfium, content: Vec<u8>) -> Result<Opened, Unopened> {
    // SAFETY: PDFium reads the bytes until the document is closed, and they
    // are kept beside its handle in `Opened`: moving a Vec does not move them.
    let raw = unsafe { pdfium.FPDF_LoadMemDocument64(&content, None) };
    if raw.is_null() {
        // SAFETY: no handle is asked of.
        let error = unsafe { pdfium.FPDF_GetLastError() };
        let why = format!("PDFium did not open the document: error {error}");
        return Err(if error == FPDF_ERR_PASSWORD {
            Unopened::Encrypted(PdfEncrypted(why))
        } else {
            Unopened::Unreadable(PdfUnreadable(why))
        });
    }
    let mut document = Opened {
        pdfium,
        raw,
        form: null_mut(),
        pages: 0,
        _form_info: None,
        _content: content,
    };
    // SAFETY: the document is open.
    let pages = unsafe { pdfium.FPDF_GetPageCount(raw) };
    if pages < 1 {
        return Err(Unopened::Unreadable(PdfUnreadable(
            "the document has no page".to_owned(),
        )));
    }
    document.pages = pages;
    // The form is started before a page is loaded: a widget's value reads
    // empty otherwise.
    // SAFETY: the document is open.
    if unsafe { pdfium.FPDF_GetFormType(raw) } != FORMTYPE_NONE {
        // SAFETY: every member of the structure is a number, a pointer or a
        // function that may be absent, so all zero is one.
        let mut info: Box<FPDF_FORMFILLINFO> = Box::new(unsafe { std::mem::zeroed() });
        info.version = 2;
        // SAFETY: the document is open, and `info` is kept in `Opened` as long
        // as the form is.
        let form = unsafe { pdfium.FPDFDOC_InitFormFillEnvironment(raw, &mut *info) };
        if form.is_null() {
            return Err(Unopened::Unreadable(PdfUnreadable(
                "PDFium did not start the document's form".to_owned(),
            )));
        }
        document.form = form;
        document._form_info = Some(info);
    }
    Ok(document)
}

/// One page, loaded, with the form told of it.
struct Page<'d> {
    document: &'d Opened,
    raw: FPDF_PAGE,
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        let pdfium = self.document.pdfium;
        // SAFETY: the page is this value's, and its document is open.
        unsafe {
            if !self.document.form.is_null() {
                pdfium.FORM_OnBeforeClosePage(self.raw, self.document.form);
            }
            pdfium.FPDF_ClosePage(self.raw);
        }
    }
}

fn page(document: &Opened, index: c_int) -> Result<Page<'_>, PdfUnreadable> {
    let pdfium = document.pdfium;
    // SAFETY: the document is open, and the index is one of its pages'.
    let raw = unsafe { pdfium.FPDF_LoadPage(document.raw, index) };
    if raw.is_null() {
        return unreadable(format!("PDFium did not load page {}", index + 1));
    }
    if !document.form.is_null() {
        // SAFETY: the page was just loaded, of the document whose form this is.
        unsafe { pdfium.FORM_OnAfterLoadPage(raw, document.form) };
    }
    Ok(Page { document, raw })
}

// ── Runs ──────────────────────────────────────────────────────────────

/// The text of one page, as PDFium laid it out.
struct TextPage<'p> {
    pdfium: &'static Pdfium,
    raw: FPDF_TEXTPAGE,
    _page: &'p Page<'p>,
}

impl Drop for TextPage<'_> {
    fn drop(&mut self) {
        // SAFETY: the text page is this value's, and its page is loaded.
        unsafe { self.pdfium.FPDFText_ClosePage(self.raw) };
    }
}

impl TextPage<'_> {
    fn count(&self) -> Result<c_int, PdfUnreadable> {
        // SAFETY: the text page is loaded.
        let count = unsafe { self.pdfium.FPDFText_CountChars(self.raw) };
        if count < 0 {
            return unreadable("PDFium did not count the characters of a page");
        }
        Ok(count)
    }

    /// The code PDFium has at `index`, which is less than the count.
    fn code(&self, index: c_int) -> c_uint {
        // SAFETY: the text page is loaded, and `index` is one of its characters.
        unsafe { self.pdfium.FPDFText_GetUnicode(self.raw, index) }
    }

    /// The character at `index`, and how many of PDFium's characters it is:
    /// two for one outside the basic plane.
    fn character(&self, index: c_int, count: c_int) -> (char, c_int) {
        let code = self.code(index);
        if (0xD800..=0xDBFF).contains(&code) && index + 1 < count {
            let low = self.code(index + 1);
            if (0xDC00..=0xDFFF).contains(&low) {
                let joined = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                if let Some(character) = char::from_u32(joined) {
                    return (character, 2);
                }
            }
        }
        (
            char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER),
            1,
        )
    }

    /// The run of PDFium's characters `first` to `last`, placed by its
    /// baseline.
    fn run(
        &self,
        first: c_int,
        last: c_int,
        text: String,
        ends_line: bool,
    ) -> Result<Run, PdfUnreadable> {
        let pdfium = self.pdfium;
        let (mut x, mut y) = (0.0, 0.0);
        // SAFETY: the text page is loaded, `first` is one of its characters,
        // and the two places written are this function's.
        answered(
            unsafe { pdfium.FPDFText_GetCharOrigin(self.raw, first, &mut x, &mut y) },
            "where a character is set down",
        )?;
        // The loose box of a glyph ends where its advance does, which the box
        // of its ink does not.
        let mut loose = FS_RECTF {
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        };
        // SAFETY: as above, for `last`.
        answered(
            unsafe { pdfium.FPDFText_GetLooseCharBox(self.raw, last, &mut loose) },
            "where a character's advance ends",
        )?;
        // The font's size is in the text's own units, and the text's matrix
        // scales it to the page.
        let mut matrix = FS_MATRIX {
            a: 0.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            e: 0.0,
            f: 0.0,
        };
        // SAFETY: as above.
        answered(
            unsafe { pdfium.FPDFText_GetMatrix(self.raw, first, &mut matrix) },
            "a character's text matrix",
        )?;
        // SAFETY: as above.
        let size = unsafe { pdfium.FPDFText_GetFontSize(self.raw, first) };
        Ok(Run {
            text,
            x,
            y,
            width: (f64::from(loose.right) - x).abs(),
            height: size * f64::from(matrix.c).hypot(f64::from(matrix.d)),
            ends_line,
        })
    }

    /// The words of the page, in PDFium's order, each ended where PDFium's own
    /// text has white space, a NUL or a line end.
    fn words(&self) -> Result<Vec<Run>, PdfUnreadable> {
        let count = self.count()?;
        let mut runs: Vec<Run> = Vec::new();
        let mut letters = String::new();
        let (mut first, mut last, mut index) = (0, 0, 0);
        while index < count {
            let (character, taken) = self.character(index, count);
            if character == LINE_END_HYPHEN {
                if letters.is_empty() {
                    first = index;
                }
                letters.push('-');
                runs.push(self.run(first, index, std::mem::take(&mut letters), true)?);
            } else if character == '\r' || character == '\n' {
                if !letters.is_empty() {
                    runs.push(self.run(first, last, std::mem::take(&mut letters), true)?);
                } else if let Some(previous) = runs.last_mut() {
                    previous.ends_line = true;
                }
            } else if character.is_whitespace() || character == '\0' {
                if !letters.is_empty() {
                    runs.push(self.run(first, last, std::mem::take(&mut letters), false)?);
                }
            } else {
                if letters.is_empty() {
                    first = index;
                }
                last = index + taken - 1;
                letters.push(character);
            }
            index += taken;
        }
        if !letters.is_empty() {
            runs.push(self.run(first, last, letters, false)?);
        }
        Ok(runs)
    }
}

pub(crate) fn runs(
    pdfium: &'static Pdfium,
    document: &Opened,
    index: c_int,
) -> Result<Vec<Run>, PdfUnreadable> {
    let page = page(document, index)?;
    // SAFETY: the page is loaded.
    let raw = unsafe { pdfium.FPDFText_LoadPage(page.raw) };
    if raw.is_null() {
        return unreadable(format!(
            "PDFium did not lay out the text of page {}",
            index + 1
        ));
    }
    TextPage {
        pdfium,
        raw,
        _page: &page,
    }
    .words()
}

// ── The form ──────────────────────────────────────────────────────────

/// One annotation of a page.
struct Annotation<'p> {
    pdfium: &'static Pdfium,
    raw: FPDF_ANNOTATION,
    _page: &'p Page<'p>,
}

impl Drop for Annotation<'_> {
    fn drop(&mut self) {
        // SAFETY: the annotation is this value's, and its page is loaded.
        unsafe { self.pdfium.FPDFPage_CloseAnnot(self.raw) };
    }
}

/// A text PDFium writes of a widget's field: its name, or its value.
#[derive(Clone, Copy)]
enum FieldText {
    Name,
    Value,
}

impl Annotation<'_> {
    /// Asks PDFium to write a text of the widget's field into `buffer`, of
    /// `length` bytes, and answers how many bytes the text is: UTF-16 with the
    /// low byte first, and two bytes of zero after it.
    ///
    /// # Safety
    ///
    /// `buffer` is null with a `length` of 0, or holds `length` bytes.
    unsafe fn write(
        &self,
        form: FPDF_FORMHANDLE,
        text: FieldText,
        buffer: *mut FPDF_WCHAR,
        length: c_ulong,
    ) -> c_ulong {
        // SAFETY: the form and the annotation are open, and the caller holds
        // to what `buffer` is.
        unsafe {
            match text {
                FieldText::Name => self
                    .pdfium
                    .FPDFAnnot_GetFormFieldName(form, self.raw, buffer, length),
                FieldText::Value => self
                    .pdfium
                    .FPDFAnnot_GetFormFieldValue(form, self.raw, buffer, length),
            }
        }
    }

    /// A text of the widget's field. Empty where the field has none; a code
    /// that is no character is U+FFFD.
    fn field_text(&self, form: FPDF_FORMHANDLE, text: FieldText) -> String {
        // SAFETY: a null buffer of no bytes.
        let size = unsafe { self.write(form, text, null_mut(), 0) };
        if size <= 2 {
            return String::new();
        }
        let size = usize::try_from(size).expect("a text PDFium writes fits in memory");
        let mut written: Vec<FPDF_WCHAR> = vec![0; size.div_ceil(2)];
        // SAFETY: `written` holds at least `size` bytes.
        unsafe { self.write(form, text, written.as_mut_ptr(), size as c_ulong) };
        let bytes: Vec<u8> = written
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .take(size - 2)
            .collect();
        let (pairs, odd) = bytes.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        let mut decoded = String::from_utf16_lossy(&units);
        if !odd.is_empty() {
            decoded.push(char::REPLACEMENT_CHARACTER);
        }
        decoded
    }
}

pub(crate) fn fields(
    pdfium: &'static Pdfium,
    document: &Opened,
) -> Result<Vec<FormField>, PdfUnreadable> {
    let form = document.form;
    if form.is_null() {
        return Ok(Vec::new());
    }
    let mut fields = Vec::new();
    for index in 0..document.pages {
        let page = page(document, index)?;
        // SAFETY: the page is loaded.
        let count = unsafe { pdfium.FPDFPage_GetAnnotCount(page.raw) };
        for at in 0..count {
            // SAFETY: the page is loaded, and `at` is one of its annotations.
            let raw = unsafe { pdfium.FPDFPage_GetAnnot(page.raw, at) };
            if raw.is_null() {
                return unreadable(format!(
                    "PDFium did not open annotation {at} of page {}",
                    index + 1
                ));
            }
            let annotation = Annotation {
                pdfium,
                raw,
                _page: &page,
            };
            // SAFETY: the annotation is open.
            if unsafe { pdfium.FPDFAnnot_GetSubtype(annotation.raw) } != FPDF_ANNOT_WIDGET {
                continue;
            }
            let mut rectangle = FS_RECTF {
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            };
            // SAFETY: the annotation is open, and the place written is this
            // function's.
            answered(
                unsafe { pdfium.FPDFAnnot_GetRect(annotation.raw, &mut rectangle) },
                "a widget's rectangle",
            )?;
            let (left, bottom) = (f64::from(rectangle.left), f64::from(rectangle.bottom));
            let (right, top) = (f64::from(rectangle.right), f64::from(rectangle.top));
            fields.push(FormField {
                name: annotation.field_text(form, FieldText::Name),
                value: annotation.field_text(form, FieldText::Value),
                page: u64::try_from(index + 1).expect("a page's number is a count"),
                x: if right < left { right } else { left },
                y: if top < bottom { top } else { bottom },
                width: (right - left).abs(),
                height: (top - bottom).abs(),
            });
        }
    }
    Ok(fields)
}

// ── Images ────────────────────────────────────────────────────────────

/// What a page object is painted in: the page, or a form object of it.
#[derive(Clone, Copy)]
enum Parent {
    Page(FPDF_PAGE),
    Form(FPDF_PAGEOBJECT),
}

/// The image objects painted in `parent`, and in the forms it paints to
/// `DEEPEST_FORM`, in the order they are painted: a form's images where the
/// form is painted, before the objects painted after it. They are the page's:
/// none outlives it.
fn image_objects(
    pdfium: &Pdfium,
    parent: Parent,
    level: u32,
    found: &mut Vec<FPDF_PAGEOBJECT>,
) -> Result<(), PdfUnreadable> {
    // SAFETY: the page, and any form object of it, is loaded.
    let count = unsafe {
        match parent {
            Parent::Page(page) => pdfium.FPDFPage_CountObjects(page),
            Parent::Form(form) => pdfium.FPDFFormObj_CountObjects(form),
        }
    };
    if count < 0 {
        return unreadable("PDFium did not count the objects a page paints");
    }
    for at in 0..count {
        // SAFETY: as above, and `at` is one of its objects.
        let object = unsafe {
            match parent {
                Parent::Page(page) => pdfium.FPDFPage_GetObject(page, at),
                Parent::Form(form) => pdfium.FPDFFormObj_GetObject(form, at as c_ulong),
            }
        };
        if object.is_null() {
            return unreadable("PDFium did not answer an object a page paints");
        }
        // SAFETY: the object is the page's, and the page is loaded.
        let kind = unsafe { pdfium.FPDFPageObj_GetType(object) };
        if kind == FPDF_PAGEOBJ_UNKNOWN as c_int {
            return unreadable("PDFium did not answer what an object a page paints is");
        }
        if kind == FPDF_PAGEOBJ_IMAGE as c_int {
            found.push(object);
        }
        if kind == FPDF_PAGEOBJ_FORM as c_int && level < DEEPEST_FORM - 1 {
            image_objects(pdfium, Parent::Form(object), level + 1, found)?;
        }
    }
    Ok(())
}

fn images(pdfium: &Pdfium, page: &Page<'_>) -> Result<Vec<FPDF_PAGEOBJECT>, PdfUnreadable> {
    let mut found = Vec::new();
    image_objects(pdfium, Parent::Page(page.raw), 0, &mut found)?;
    Ok(found)
}

pub(crate) fn placed(
    pdfium: &'static Pdfium,
    document: &Opened,
    index: c_int,
) -> Result<Vec<PlacedImage>, PdfUnreadable> {
    let page = page(document, index)?;
    let mut placed = Vec::new();
    for (at, image) in images(pdfium, &page)?.into_iter().enumerate() {
        let (mut width, mut height): (c_uint, c_uint) = (0, 0);
        // SAFETY: the image is the page's, the page is loaded, and the places
        // written are this function's.
        answered(
            unsafe { pdfium.FPDFImageObj_GetImagePixelSize(image, &mut width, &mut height) },
            "how many pixels an image is",
        )?;
        let mut matrix = FS_MATRIX {
            a: 0.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            e: 0.0,
            f: 0.0,
        };
        // SAFETY: as above.
        answered(
            unsafe { pdfium.FPDFPageObj_GetMatrix(image, &mut matrix) },
            "where an image is placed",
        )?;
        placed.push(PlacedImage {
            index: at,
            width,
            height,
            matrix: Matrix {
                a: f64::from(matrix.a),
                b: f64::from(matrix.b),
                c: f64::from(matrix.c),
                d: f64::from(matrix.d),
                e: f64::from(matrix.e),
                f: f64::from(matrix.f),
            },
        });
    }
    Ok(placed)
}

/// A bitmap PDFium made of an image.
struct Bitmap {
    pdfium: &'static Pdfium,
    raw: FPDF_BITMAP,
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: the bitmap is this value's, and was made for it alone.
        unsafe { self.pdfium.FPDFBitmap_Destroy(self.raw) };
    }
}

impl Bitmap {
    /// The bitmap as red, green and blue, with no bytes between rows. See the
    /// crate's documentation.
    fn pixels(&self) -> Result<Pixels, PdfUnreadable> {
        let pdfium = self.pdfium;
        // SAFETY: the bitmap is this value's.
        let (width, height, stride, format, buffer) = unsafe {
            (
                pdfium.FPDFBitmap_GetWidth(self.raw),
                pdfium.FPDFBitmap_GetHeight(self.raw),
                pdfium.FPDFBitmap_GetStride(self.raw),
                pdfium.FPDFBitmap_GetFormat(self.raw),
                pdfium.FPDFBitmap_GetBuffer(self.raw),
            )
        };
        let Some(channels) = bitmap_channels(format) else {
            return unreadable(format!(
                "PDFium decoded an image to its bitmap format {format}, which is no layout this reader knows"
            ));
        };
        let (Ok(across), Ok(down), Ok(stride)) = (
            u32::try_from(width),
            u32::try_from(height),
            usize::try_from(stride),
        ) else {
            return unreadable(format!(
                "PDFium decoded an image to a bitmap {width} by {height}, of rows {stride} bytes"
            ));
        };
        let row = across as usize * channels;
        if row > stride || buffer.is_null() {
            return unreadable(format!(
                "PDFium decoded an image to rows of {stride} bytes, which {across} pixels of {channels} bytes do not fit"
            ));
        }
        // SAFETY: PDFium holds `stride` bytes for each of the bitmap's rows,
        // until the bitmap is destroyed, which is after this.
        let held =
            unsafe { std::slice::from_raw_parts(buffer as *const u8, stride * down as usize) };
        let mut rgb = Vec::with_capacity(across as usize * down as usize * 3);
        for top in (0..down as usize).map(|line| line * stride) {
            for pixel in held[top..top + row].chunks_exact(channels) {
                match pixel {
                    [grey] => rgb.extend_from_slice(&[*grey, *grey, *grey]),
                    [blue, green, red, ..] => rgb.extend_from_slice(&[*red, *green, *blue]),
                    _ => {
                        return unreadable(format!(
                            "PDFium decoded an image to {channels} bytes for each pixel, which is no layout this reader knows"
                        ));
                    }
                }
            }
        }
        Pixels::new(across, down, rgb).map_err(|not| PdfUnreadable(not.to_string()))
    }
}

/// One image's pixels. `None` for an image PDFium does not decode.
pub(crate) fn decoded(
    pdfium: &'static Pdfium,
    document: &Opened,
    index: c_int,
    at: usize,
) -> Result<Option<Pixels>, PdfUnreadable> {
    let page = page(document, index)?;
    let Some(&image) = images(pdfium, &page)?.get(at) else {
        return unreadable(format!("page {} paints no image {at}", index + 1));
    };
    // SAFETY: the image is the page's, and the page is loaded.
    let raw = unsafe { pdfium.FPDFImageObj_GetBitmap(image) };
    if raw.is_null() {
        return Ok(None);
    }
    Bitmap { pdfium, raw }.pixels().map(Some)
}
