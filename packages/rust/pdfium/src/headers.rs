//! The numbers of PDFium's headers the reader compares PDFium's answers with,
//! which pdfium-render does not export. Each is spelled as PDFium spells it,
//! and the tests below hold each to the `#define` of the headers shipped with
//! the PDFium this process is linked against, and the bitmap formats to every
//! one those headers define.

use std::os::raw::{c_int, c_ulong};

/// fpdfview.h: what `FPDF_GetLastError` answers of a document that asks for a
/// password.
pub(crate) const FPDF_ERR_PASSWORD: c_ulong = 4;

/// fpdf_annot.h: the subtype of a widget, the annotation a form's field is
/// drawn by.
pub(crate) const FPDF_ANNOT_WIDGET: c_int = 20;

/// fpdf_formfill.h: the form type of a document with no form.
pub(crate) const FORMTYPE_NONE: c_int = 0;

/// fpdfview.h's bitmap formats, by their names there, and how many bytes each
/// pixel of a bitmap of that format is: none for the format that is none.
const BITMAP_FORMATS: [(&str, c_int, Option<usize>); 6] = [
    ("FPDFBitmap_Unknown", 0, None),
    ("FPDFBitmap_Gray", 1, Some(1)),
    ("FPDFBitmap_BGR", 2, Some(3)),
    ("FPDFBitmap_BGRx", 3, Some(4)),
    ("FPDFBitmap_BGRA", 4, Some(4)),
    ("FPDFBitmap_BGRA_Premul", 5, Some(4)),
];

/// How many bytes each pixel of a bitmap of `format` is. None for a format
/// that has no pixels, or that fpdfview.h did not define.
pub(crate) fn bitmap_channels(format: c_int) -> Option<usize> {
    BITMAP_FORMATS
        .iter()
        .find(|(_, number, _)| *number == format)
        .and_then(|(_, _, channels)| *channels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PdfiumReader, stamp};
    use pdfium_render::prelude::{FPDF_PAGEOBJ_FORM, FPDF_PAGEOBJ_IMAGE, FPDF_PAGEOBJ_UNKNOWN};
    use std::collections::BTreeMap;

    /// Every `#define` with a value in the headers shipped with the PDFium
    /// this process is linked against, by name: each value it is given.
    fn defines() -> BTreeMap<String, Vec<String>> {
        // Binds PDFium, so that its library is mapped.
        PdfiumReader::new().expect("the PDFium reader is made");
        let include = stamp::root()
            .expect("the PDFium this process is linked against was unpacked whole")
            .join("include");
        let mut defined: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let headers = std::fs::read_dir(&include)
            .unwrap_or_else(|error| panic!("{} reads: {error}", include.display()));
        for header in headers {
            let path = header.expect("an entry of the headers reads").path();
            if path.extension().is_none_or(|extension| extension != "h") {
                continue;
            }
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{} reads: {error}", path.display()));
            for line in text.lines() {
                let Some(definition) = line.trim_start().strip_prefix("#define") else {
                    continue;
                };
                let mut words = definition.split_whitespace();
                if let (Some(name), Some(value)) = (words.next(), words.next()) {
                    defined
                        .entry(name.to_owned())
                        .or_default()
                        .push(value.to_owned());
                }
            }
        }
        assert!(
            !defined.is_empty(),
            "{} defines nothing: a census of nothing passes on silence",
            include.display()
        );
        defined
    }

    /// The one number the headers define `name` as.
    fn defined(defines: &BTreeMap<String, Vec<String>>, name: &str) -> i128 {
        match defines.get(name).map(Vec::as_slice) {
            Some([value]) => value
                .parse()
                .unwrap_or_else(|_| panic!("{name} is defined as {value}, which is no number")),
            stated => panic!("the headers define {name} as {stated:?}, and not once as one number"),
        }
    }

    #[test]
    fn each_number_restated_here_is_the_one_pdfium_s_headers_define() {
        let defines = defines();
        assert_eq!(
            defined(&defines, "FPDF_ERR_PASSWORD"),
            i128::from(FPDF_ERR_PASSWORD)
        );
        assert_eq!(
            defined(&defines, "FPDF_ANNOT_WIDGET"),
            i128::from(FPDF_ANNOT_WIDGET)
        );
        assert_eq!(
            defined(&defines, "FORMTYPE_NONE"),
            i128::from(FORMTYPE_NONE)
        );
        // pdfium-render's own, from the headers of the API its feature names,
        // held to the headers of the PDFium it is bound to.
        assert_eq!(
            defined(&defines, "FPDF_PAGEOBJ_UNKNOWN"),
            i128::from(FPDF_PAGEOBJ_UNKNOWN)
        );
        assert_eq!(
            defined(&defines, "FPDF_PAGEOBJ_IMAGE"),
            i128::from(FPDF_PAGEOBJ_IMAGE)
        );
        assert_eq!(
            defined(&defines, "FPDF_PAGEOBJ_FORM"),
            i128::from(FPDF_PAGEOBJ_FORM)
        );
    }

    #[test]
    fn the_bitmap_formats_are_every_one_pdfium_s_headers_define() {
        let defines = defines();
        let headers: BTreeMap<&str, i128> = defines
            .keys()
            .filter(|name| name.starts_with("FPDFBitmap_"))
            .map(|name| (name.as_str(), defined(&defines, name)))
            .collect();
        let here: BTreeMap<&str, i128> = BITMAP_FORMATS
            .iter()
            .map(|(name, number, _)| (*name, i128::from(*number)))
            .collect();
        assert_eq!(here, headers);
    }
}
