# xynolog-pdf-text

How a PDF becomes a text, and where each word of it is on its pages; or the
name the document is declined by.

**Not published.** It is a crate of this workspace, built into the
[Smelter](../../../smelter/README.md). It reads no file and no pixels itself.
What does is behind two traits, `PdfReader` and `OcrEngine`, which
[`xynolog-pdfium`](../pdfium/README.md) and
[`xynolog-tesseract`](../tesseract/README.md) implement.
`scripts/check-dependency-boundaries.sh` holds that this crate links neither,
no library of PDFium's or Tesseract's, and no network crate, and its
`clippy.toml` that it starts no process.

| Module | What it holds |
|---|---|
| `extraction` | `PdfExtractor`: a document sorted into its class, and read that class's way |
| `pdf_reader` | `PdfReader` and `PdfDocument`: what a reader hands over of a file. The words and where each is, a form's fields, and the images with their pixels |
| `ocr_engine` | `OcrEngine`: what an engine hands over of an image. Paragraphs of lines of words, and how sure it was |
| `anchoring` | `anchor_runs`: the one rule that makes a page's text from its words |
| `ocr_text` | The text of an image an engine read, and where each word of it is on the page |
| `tables` | A page that is a grid of cells, found from where its words are, and written as rows |
| `png` | Pixels as a PNG, for an engine that takes one |
| `scripted` | A reader and an engine that read nothing and answer what a test states |

Every offset counts Unicode code points.

The tests here run on `scripted`. Protocol's
[`extraction-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/smelter/extraction_cases.ml)
is run with the real reader and the real engine, in `xynolog-pdfium`'s
`tests/extraction_cases.rs`.
