# xynolog-tesseract

[`xynolog-pdf-text`](../pdf-text/README.md)'s `OcrEngine`: an image read by
the `tesseract` program, run once for each image.

**Not published.** It is a crate of this workspace, built into the
[Smelter](../../../smelter/README.md), whose binary alone links it.
`scripts/check-dependency-boundaries.sh` holds that, and that this crate links
no library of Tesseract's, no PDF reader and no network crate.

- **What it asks for** is the English data, the neural engine alone, and a
  table of the words found, each with its box and how sure the program was.
- **An image with nothing legible** is read as nothing. A program that is not
  installed, exits with a failure or prints anything else is `OcrFailed`.
- **A caller who stops waiting** ends the program reading its image.
- **The stamp** is the program's version, and the first eight characters of the
  SHA-256 of the English data it reads. It is taken when a `TesseractEngine`
  is made.

`src/tests.rs` holds how the program is run, with a stand-in for it.
`tests/engine.rs` runs the real one, so `make test-rust` runs both in its
Alpine container.
