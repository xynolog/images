//! P1's spike: pdfium.py and anchor_runs, ported call for call onto
//! pdfium-render's raw bindings, dumping everything they read.
//!
//! Usage: pdfium-spike <libpdfium.so or -> <documents dir> <out.json>
//!
//! The dump's shape is dump.py's, key for key. Every float is written as its
//! IEEE-754 bits, so two dumps are equal only if every number is.

use pdfium_render::prelude::*;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::os::raw::{c_int, c_uint, c_ulong};
use std::ptr::null_mut;

// Numbers pdfium-render's bindings module does not re-export.
const FPDF_ERR_PASSWORD: c_ulong = 4;
const FPDF_ANNOT_WIDGET: c_int = 20;
const FORMTYPE_NONE: c_int = 0;
const FPDF_PAGEOBJ_UNKNOWN: c_int = 0;
const DEEPEST_FORM: u32 = 15;

type B = dyn PdfiumLibraryBindings;

fn bits(value: f64) -> Value {
    Value::String(format!("{:016x}", value.to_bits()))
}

/// Python's str.isspace(): Unicode's White_Space and U+001C..U+001F.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

#[derive(Debug)]
enum Failure {
    Encrypted,
    Unreadable(String),
}

type Read<T> = Result<T, Failure>;

fn unreadable<T>(what: &str) -> Read<T> {
    Err(Failure::Unreadable(what.to_string()))
}

struct Document<'b> {
    b: &'b B,
    raw: FPDF_DOCUMENT,
    form: FPDF_FORMHANDLE,
    _form_info: Option<Box<FPDF_FORMFILLINFO>>,
    pages: c_int,
}

impl Drop for Document<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.form.is_null() {
                self.b.FPDFDOC_ExitFormFillEnvironment(self.form);
            }
            self.b.FPDF_CloseDocument(self.raw);
        }
    }
}

/// pdfium.py's _opened, through pypdfium2's PdfDocument(bytes) and init_forms().
fn open<'b>(b: &'b B, content: &[u8]) -> Read<Document<'b>> {
    let raw = unsafe { b.FPDF_LoadMemDocument64(content, None) };
    if unsafe { b.FPDF_GetPageCount(raw) } < 1 {
        let code = unsafe { b.FPDF_GetLastError() };
        if !raw.is_null() {
            unsafe { b.FPDF_CloseDocument(raw) };
        }
        return if code == FPDF_ERR_PASSWORD {
            Err(Failure::Encrypted)
        } else {
            Err(Failure::Unreadable(format!("load failed, error {code}")))
        };
    }
    let mut document = Document {
        b,
        raw,
        form: null_mut(),
        _form_info: None,
        pages: 0,
    };
    if unsafe { b.FPDF_GetFormType(raw) } != FORMTYPE_NONE {
        let mut info: Box<FPDF_FORMFILLINFO> = Box::new(unsafe { std::mem::zeroed() });
        info.version = 2;
        let form = unsafe { b.FPDFDOC_InitFormFillEnvironment(raw, &mut *info) };
        if form.is_null() {
            return unreadable("form env failed");
        }
        document.form = form;
        document._form_info = Some(info);
    }
    document.pages = unsafe { b.FPDF_GetPageCount(raw) };
    Ok(document)
}

struct Page<'d, 'b> {
    document: &'d Document<'b>,
    raw: FPDF_PAGE,
}

impl Drop for Page<'_, '_> {
    fn drop(&mut self) {
        let b = self.document.b;
        unsafe {
            if !self.document.form.is_null() {
                b.FORM_OnBeforeClosePage(self.raw, self.document.form);
            }
            b.FPDF_ClosePage(self.raw);
        }
    }
}

fn page<'d, 'b>(document: &'d Document<'b>, index: c_int) -> Read<Page<'d, 'b>> {
    let b = document.b;
    let raw = unsafe { b.FPDF_LoadPage(document.raw, index) };
    if raw.is_null() {
        return unreadable("Failed to load page.");
    }
    if !document.form.is_null() {
        unsafe { b.FORM_OnAfterLoadPage(raw, document.form) };
    }
    Ok(Page { document, raw })
}

struct TextPage<'b> {
    b: &'b B,
    raw: FPDF_TEXTPAGE,
}

impl Drop for TextPage<'_> {
    fn drop(&mut self) {
        unsafe { self.b.FPDFText_ClosePage(self.raw) };
    }
}

fn text_page<'b>(b: &'b B, page: &Page) -> Read<TextPage<'b>> {
    let raw = unsafe { b.FPDFText_LoadPage(page.raw) };
    if raw.is_null() {
        return unreadable("Failed to load text page.");
    }
    Ok(TextPage { b, raw })
}

fn count_chars(b: &B, text: &TextPage) -> Read<c_int> {
    let count = unsafe { b.FPDFText_CountChars(text.raw) };
    if count == -1 {
        return unreadable("Failed to get character count.");
    }
    Ok(count)
}

fn zero_rect() -> FS_RECTF {
    FS_RECTF {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    }
}

fn zero_matrix() -> FS_MATRIX {
    FS_MATRIX {
        a: 0.0,
        b: 0.0,
        c: 0.0,
        d: 0.0,
        e: 0.0,
        f: 0.0,
    }
}

// ── Raw, character by character ─────────────────────────────────────────

fn raw_characters(b: &B, document: &Document, index: c_int) -> Read<Value> {
    let page = page(document, index)?;
    let text = text_page(b, &page)?;
    let count = count_chars(b, &text)?;
    let mut chars = Vec::new();
    for i in 0..count {
        let code = unsafe { b.FPDFText_GetUnicode(text.raw, i) };
        let (mut x, mut y) = (0f64, 0f64);
        let origin_ok = unsafe { b.FPDFText_GetCharOrigin(text.raw, i, &mut x, &mut y) };
        let mut rect = zero_rect();
        let box_ok = unsafe { b.FPDFText_GetLooseCharBox(text.raw, i, &mut rect) };
        let size = unsafe { b.FPDFText_GetFontSize(text.raw, i) };
        let mut m = zero_matrix();
        let matrix_ok = unsafe { b.FPDFText_GetMatrix(text.raw, i, &mut m) };
        chars.push(json!({
            "code": code,
            "origin_ok": origin_ok,
            "x": bits(x),
            "y": bits(y),
            "box_ok": box_ok,
            "box": [bits(rect.left as f64), bits(rect.bottom as f64), bits(rect.right as f64), bits(rect.top as f64)],
            "size": bits(size),
            "matrix_ok": matrix_ok,
            "matrix": [bits(m.a as f64), bits(m.b as f64), bits(m.c as f64), bits(m.d as f64), bits(m.e as f64), bits(m.f as f64)],
        }));
    }
    Ok(json!({ "count": count, "chars": chars }))
}

// ── Runs, as pdfium.py's _words and _run make them ──────────────────────

struct Run {
    text: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    ends_line: bool,
}

fn character(b: &B, text: &TextPage, index: c_int, count: c_int) -> (char, c_int) {
    let code: c_uint = unsafe { b.FPDFText_GetUnicode(text.raw, index) };
    if (0xD800..=0xDBFF).contains(&code) && index + 1 < count {
        let low: c_uint = unsafe { b.FPDFText_GetUnicode(text.raw, index + 1) };
        if (0xDC00..=0xDFFF).contains(&low) {
            let joined = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
            return (char::from_u32(joined).expect("a surrogate pair is a character"), 2);
        }
    }
    match char::from_u32(code) {
        Some(c) => (c, 1),
        None => ('\u{FFFD}', 1),
    }
}

fn run(b: &B, text: &TextPage, first: c_int, last: c_int, word: String, ends_line: bool) -> Read<Run> {
    let (mut x, mut y) = (0f64, 0f64);
    if unsafe { b.FPDFText_GetCharOrigin(text.raw, first, &mut x, &mut y) } == 0 {
        return unreadable("PDFium did not answer where a character is set down");
    }
    let mut rect = zero_rect();
    if unsafe { b.FPDFText_GetLooseCharBox(text.raw, last, &mut rect) } == 0 {
        return unreadable("Failed to get charbox.");
    }
    let right = rect.right as f64;
    let mut m = zero_matrix();
    if unsafe { b.FPDFText_GetMatrix(text.raw, first, &mut m) } == 0 {
        return unreadable("PDFium did not answer a character's text matrix");
    }
    let size = unsafe { b.FPDFText_GetFontSize(text.raw, first) };
    let height = size * (m.c as f64).hypot(m.d as f64);
    Ok(Run {
        text: word,
        x,
        y,
        width: (right - x).abs(),
        height,
        ends_line,
    })
}

fn words(b: &B, text: &TextPage) -> Read<Vec<Run>> {
    let count = count_chars(b, text)?;
    let mut runs: Vec<Run> = Vec::new();
    let mut letters = String::new();
    let (mut first, mut last, mut index) = (0, 0, 0);
    while index < count {
        let (c, taken) = character(b, text, index, count);
        if c == '\u{2}' {
            if letters.is_empty() {
                first = index;
            }
            letters.push('-');
            runs.push(run(b, text, first, index, std::mem::take(&mut letters), true)?);
        } else if c == '\r' || c == '\n' {
            if !letters.is_empty() {
                runs.push(run(b, text, first, last, std::mem::take(&mut letters), true)?);
            } else if let Some(previous) = runs.last_mut() {
                previous.ends_line = true;
            }
        } else if is_space(c) || c == '\0' {
            if !letters.is_empty() {
                runs.push(run(b, text, first, last, std::mem::take(&mut letters), false)?);
            }
        } else {
            if letters.is_empty() {
                first = index;
            }
            last = index + taken - 1;
            letters.push(c);
        }
        index += taken;
    }
    if !letters.is_empty() {
        runs.push(run(b, text, first, last, letters, false)?);
    }
    Ok(runs)
}

fn runs(b: &B, document: &Document, index: c_int) -> Read<Vec<Run>> {
    let page = page(document, index)?;
    let text = text_page(b, &page)?;
    words(b, &text)
}

fn run_json(run: &Run) -> Value {
    json!({
        "text": run.text,
        "x": bits(run.x),
        "y": bits(run.y),
        "width": bits(run.width),
        "height": bits(run.height),
        "ends_line": run.ends_line,
    })
}

/// anchoring.py's anchor_runs: the page's text, and an item for each word.
fn anchor_runs(runs: &[Run], page: usize) -> (String, Value) {
    let mut items = Vec::new();
    let mut text = String::new();
    let mut length = 0usize;
    for run in runs {
        if run.text.chars().any(|c| !is_space(c)) {
            let end = length + run.text.chars().count();
            items.push(json!([
                length,
                end,
                page,
                bits(run.x),
                bits(run.y),
                bits(run.width),
                bits(run.height)
            ]));
            text.push_str(&run.text);
            text.push(if run.ends_line { '\n' } else { ' ' });
            length = end + 1;
        } else if run.ends_line {
            text.push('\n');
            length += 1;
        }
    }
    let anchored = json!({ "text": text, "items": items });
    (text, anchored)
}

// ── The form ────────────────────────────────────────────────────────────

type FieldText = unsafe fn(&B, FPDF_FORMHANDLE, FPDF_ANNOTATION, *mut FPDF_WCHAR, c_ulong) -> c_ulong;

unsafe fn field_name(b: &B, form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION, buffer: *mut FPDF_WCHAR, length: c_ulong) -> c_ulong {
    unsafe { b.FPDFAnnot_GetFormFieldName(form, annot, buffer, length) }
}

unsafe fn field_value(b: &B, form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION, buffer: *mut FPDF_WCHAR, length: c_ulong) -> c_ulong {
    unsafe { b.FPDFAnnot_GetFormFieldValue(form, annot, buffer, length) }
}

/// pdfium.py's _field_text: UTF-16LE with two bytes of zero after it, decoded with 'replace'.
fn field_text(b: &B, ask: FieldText, form: FPDF_FORMHANDLE, annot: FPDF_ANNOTATION) -> String {
    let size = unsafe { ask(b, form, annot, null_mut(), 0) };
    if size <= 2 {
        return String::new();
    }
    let mut written = vec![0 as FPDF_WCHAR; size.div_ceil(2) as usize];
    unsafe { ask(b, form, annot, written.as_mut_ptr(), size) };
    let bytes: Vec<u8> = written.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    let bytes = &bytes[..(size - 2) as usize];
    let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    let mut decoded = String::from_utf16_lossy(&units);
    if bytes.len() % 2 == 1 {
        decoded.push('\u{FFFD}');
    }
    decoded
}

fn fields(b: &B, document: &Document) -> Read<Value> {
    let form = document.form;
    if form.is_null() {
        return Ok(json!([]));
    }
    let mut fields = Vec::new();
    for index in 0..document.pages {
        let page = page(document, index)?;
        for at in 0..unsafe { b.FPDFPage_GetAnnotCount(page.raw) } {
            let annotation = unsafe { b.FPDFPage_GetAnnot(page.raw, at) };
            let widget = (|| -> Read<Option<Value>> {
                if unsafe { b.FPDFAnnot_GetSubtype(annotation) } != FPDF_ANNOT_WIDGET {
                    return Ok(None);
                }
                let mut r = zero_rect();
                if unsafe { b.FPDFAnnot_GetRect(annotation, &mut r) } == 0 {
                    return unreadable("PDFium did not answer a widget's rectangle");
                }
                let (left, bottom, right, top) = (r.left as f64, r.bottom as f64, r.right as f64, r.top as f64);
                Ok(Some(json!({
                    "name": field_text(b, field_name, form, annotation),
                    "value": field_text(b, field_value, form, annotation),
                    "page": index + 1,
                    "x": bits(if right < left { right } else { left }),
                    "y": bits(if top < bottom { top } else { bottom }),
                    "width": bits((right - left).abs()),
                    "height": bits((top - bottom).abs()),
                })))
            })();
            unsafe { b.FPDFPage_CloseAnnot(annotation) };
            if let Some(field) = widget? {
                fields.push(field);
            }
        }
    }
    Ok(Value::Array(fields))
}

// ── Images ──────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum Parent {
    Page(FPDF_PAGE),
    Form(FPDF_PAGEOBJECT),
}

/// pypdfium2's get_objects(filter=(FPDF_PAGEOBJ_IMAGE,), max_depth=15).
fn image_objects(b: &B, parent: Parent, level: u32, found: &mut Vec<FPDF_PAGEOBJECT>) -> Read<()> {
    let count = match parent {
        Parent::Page(page) => unsafe { b.FPDFPage_CountObjects(page) },
        Parent::Form(form) => unsafe { b.FPDFFormObj_CountObjects(form) },
    };
    if count < 0 {
        return unreadable("Failed to get number of pageobjects.");
    }
    for i in 0..count {
        let object = match parent {
            Parent::Page(page) => unsafe { b.FPDFPage_GetObject(page, i) },
            Parent::Form(form) => unsafe { b.FPDFFormObj_GetObject(form, i as c_ulong) },
        };
        if object.is_null() {
            return unreadable("Failed to get pageobject.");
        }
        let kind = unsafe { b.FPDFPageObj_GetType(object) };
        if kind == FPDF_PAGEOBJ_UNKNOWN {
            return unreadable("Failed to determine pageobject type");
        }
        if kind == FPDF_PAGEOBJ_IMAGE as c_int {
            found.push(object);
        }
        if kind == FPDF_PAGEOBJ_FORM as c_int && level < DEEPEST_FORM - 1 {
            image_objects(b, Parent::Form(object), level + 1, found)?;
        }
    }
    Ok(())
}

/// pdfium.py's _pixels: red, green and blue, no bytes between rows.
fn pixels(b: &B, bitmap: FPDF_BITMAP) -> Read<Value> {
    let (width, height, stride, format) = unsafe {
        (
            b.FPDFBitmap_GetWidth(bitmap) as usize,
            b.FPDFBitmap_GetHeight(bitmap) as usize,
            b.FPDFBitmap_GetStride(bitmap) as usize,
            b.FPDFBitmap_GetFormat(bitmap),
        )
    };
    let channels = match format {
        1 => 1,
        2 => 3,
        3..=5 => 4,
        other => return unreadable(&format!("bitmap format {other}")),
    };
    let held = unsafe { std::slice::from_raw_parts(b.FPDFBitmap_GetBuffer(bitmap) as *const u8, stride * height) };
    let mut rgb = Vec::with_capacity(width * height * 3);
    for row in 0..height {
        let line = &held[row * stride..row * stride + width * channels];
        for pixel in line.chunks_exact(channels) {
            if channels == 1 {
                rgb.extend_from_slice(&[pixel[0], pixel[0], pixel[0]]);
            } else {
                rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
        }
    }
    let digest: String = Sha256::digest(&rgb).iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(json!({ "width": width, "height": height, "sha256": digest }))
}

fn images(b: &B, document: &Document, index: c_int) -> Read<Value> {
    let page = page(document, index)?;
    let mut found = Vec::new();
    image_objects(b, Parent::Page(page.raw), 0, &mut found)?;
    let mut placed = Vec::new();
    for (at, &image) in found.iter().enumerate() {
        let (mut width, mut height): (c_uint, c_uint) = (0, 0);
        if unsafe { b.FPDFImageObj_GetImagePixelSize(image, &mut width, &mut height) } == 0 {
            return unreadable("Failed to get image size.");
        }
        let mut m = zero_matrix();
        if unsafe { b.FPDFPageObj_GetMatrix(image, &mut m) } == 0 {
            return unreadable("Failed to get matrix of pageobject.");
        }
        let bitmap = unsafe { b.FPDFImageObj_GetBitmap(image) };
        let decoded = if bitmap.is_null() {
            Value::Null
        } else {
            let decoded = pixels(b, bitmap);
            unsafe { b.FPDFBitmap_Destroy(bitmap) };
            decoded?
        };
        placed.push(json!({
            "index": at,
            "width": width,
            "height": height,
            "matrix": [bits(m.a as f64), bits(m.b as f64), bits(m.c as f64), bits(m.d as f64), bits(m.e as f64), bits(m.f as f64)],
            "pixels": decoded,
        }));
    }
    Ok(Value::Array(placed))
}

// ── The dump ────────────────────────────────────────────────────────────

fn outcome(read: Read<Value>) -> Value {
    match read {
        Ok(value) => value,
        Err(Failure::Encrypted) => json!({ "error": "PdfEncrypted" }),
        Err(Failure::Unreadable(_)) => json!({ "error": "PdfUnreadable" }),
    }
}

fn dump_document(b: &B, name: &str, content: &[u8]) -> Value {
    let mut entry = Map::new();
    entry.insert("name".into(), json!(name));
    entry.insert(
        "sha256".into(),
        json!(Sha256::digest(content).iter().map(|byte| format!("{byte:02x}")).collect::<String>()),
    );
    let document = match open(b, content) {
        Ok(document) => document,
        Err(failure) => {
            entry.insert("open".into(), outcome(Err(failure)));
            return Value::Object(entry);
        }
    };
    entry.insert("open".into(), json!({ "pages": document.pages }));
    let mut raw = Vec::new();
    let mut page_runs = Vec::new();
    let mut anchored = Vec::new();
    let mut layer = String::new();
    let mut page_images = Vec::new();
    for index in 0..document.pages {
        raw.push(outcome(raw_characters(b, &document, index)));
        match runs(b, &document, index) {
            Ok(read) => {
                let (text, anchored_page) = anchor_runs(&read, (index + 1) as usize);
                layer.push_str(&text);
                layer.push('\n');
                page_runs.push(Value::Array(read.iter().map(run_json).collect()));
                anchored.push(anchored_page);
            }
            Err(failure) => {
                let failed = outcome(Err(failure));
                page_runs.push(failed.clone());
                anchored.push(failed);
            }
        }
        page_images.push(outcome(images(b, &document, index)));
    }
    entry.insert("raw".into(), Value::Array(raw));
    entry.insert("runs".into(), Value::Array(page_runs));
    entry.insert("anchored".into(), Value::Array(anchored));
    entry.insert("text".into(), json!(layer));
    entry.insert("fields".into(), outcome(fields(b, &document)));
    entry.insert("images".into(), Value::Array(page_images));
    Value::Object(entry)
}

#[cfg(not(feature = "linked"))]
fn bindings(path: &str) -> Box<dyn PdfiumLibraryBindings> {
    match Pdfium::bind_to_library(path) {
        Ok(bindings) => bindings,
        Err(error) => {
            eprintln!("bind_to_library({path}) failed: {error:?}");
            std::process::exit(3);
        }
    }
}

#[cfg(feature = "linked")]
fn bindings(_path: &str) -> Box<dyn PdfiumLibraryBindings> {
    Pdfium::bind_to_statically_linked_library().expect("the linked PDFium binds")
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, library, documents, out] = args.as_slice() else {
        eprintln!("usage: pdfium-spike <libpdfium.so or -> <documents dir> <out.json>");
        std::process::exit(2);
    };
    let pdfium = Pdfium::new_with_config(bindings(library), PdfiumLibraryConfig::new());
    let b: &B = pdfium.bindings();
    let mut names: Vec<String> = std::fs::read_dir(documents)
        .expect("the documents directory reads")
        .map(|entry| entry.expect("an entry reads").file_name().into_string().expect("a name is text"))
        .collect();
    names.sort();
    let mut dumped = Vec::new();
    for name in &names {
        let content = std::fs::read(std::path::Path::new(documents).join(name)).expect("a document reads");
        dumped.push(dump_document(b, name, &content));
    }
    let dump = json!({ "reader": "rust", "documents": dumped });
    std::fs::write(out, serde_json::to_string(&dump).expect("the dump serializes")).expect("the dump writes");
    println!("rust: dumped {} documents to {out}", names.len());
}
