# xynolog-pdfium

[`xynolog-pdf-text`](../pdf-text/README.md)'s `PdfReader`, on PDFium, the
reader Chrome has.

**Not published.** It is a crate of this workspace, built into the
[Smelter](../../../smelter/README.md), whose binary alone links it.
`scripts/check-dependency-boundaries.sh` holds that, and that this crate links
no OCR engine and no network crate.

- **One thread.** PDFium is not safe on more than one, so every call into it is
  made on one thread, which the first `PdfiumReader` starts.
- **The only unsafe code** is in `calls`, which makes those calls.
- **It starts no process,** which its `clippy.toml` holds.
- **The stamp** names the PDFium the process has loaded, read from what is
  installed, and the version of pdfium-render.

## Which PDFium

| File | What it is |
|---|---|
| [`pdfium.json`](pdfium.json) | The build, with an archive and its SHA-256 for each architecture, and the PDFium API it pairs with |
| [`fetch.sh`](fetch.sh) | Fetches that archive, checks it and unpacks it. The Smelter's image build and `scripts/test-rust.sh` run it |
| [`check-pdfium-api.sh`](check-pdfium-api.sh) | Holds the API that `Cargo.toml` asks pdfium-render for to the one the pin names, and that one to the newest pdfium-render has for the build |

A bump of the build can change what is read. `tests/python_reader.rs` fails on
any text it changes: it holds the reader to `tests/python-reader.json`, what
the Smelter's Python reader read of the same documents.

## Tests

They need the pinned PDFium and the `tesseract` program, so `make test-rust`
runs them in its Alpine container. `tests/extraction_cases.rs` runs every case
of Protocol's
[`extraction-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/smelter/extraction_cases.ml)
with this reader and [`xynolog-tesseract`](../tesseract/README.md)'s engine.
