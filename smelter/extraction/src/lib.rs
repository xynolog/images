//! A PDF's text, and where each word of it is on its pages, as the Smelter
//! derives it: the document sorted into one class and read that class's way,
//! or declined by name (protocol/contract/SMELTER.md § A PDF's text).
//!
//! What reads the file and what reads an image are each behind a trait, and
//! everything else is worked out from what they hand over, so it is the same
//! whichever reads. PDFium's reader and the `tesseract` program's engine are
//! crates of their own: this one links no reader's or engine's library,
//! starts no process and has no unsafe code.
//!
//! Every offset counts Unicode code points (`offsets`).

#![forbid(unsafe_code)]

pub mod offsets;
