//! A page's text, made from the words drawn on it.
//!
//! `anchor_runs` is the one rule that says what a page's text is, and which
//! stretch of it each word is: a word's text, then a line feed where the word
//! ends a line of the page and a space otherwise. Whatever reads the file, a
//! page's text is made by this rule, so a rectangle drawn on a page quotes
//! the same text whoever asks.

use crate::pdf_reader::Run;
use crate::wire;
use xynolog::text_offsets::Offsets;
use xynolog::types::{AnchoredText, PdfTextItem};

/// One page's text, with an item for each word: where the word is on the
/// page, and which stretch of the text it is.
///
/// A word's stretch is the word as its reader handed it over, whole, and
/// never the separator after it. A run of white space alone is no word: it
/// adds no item and no space, and a line feed where it ends a line. White
/// space is Unicode's White_Space property.
///
/// Offsets are the page's own, from 0. Whoever puts pages together moves them
/// by the length of the text before the page.
pub fn anchor_runs(runs: &[Run], page: u64) -> AnchoredText {
    let mut items = Vec::new();
    let mut text = String::new();
    let mut length = 0;
    for run in runs {
        if !run.text.trim().is_empty() {
            let end = length + Offsets::of(&run.text).len();
            items.push(PdfTextItem {
                start: wire::stated(length),
                end: wire::stated(end),
                page,
                x: run.x,
                y: run.y,
                width: run.width,
                height: run.height,
            });
            text.push_str(&run.text);
            text.push(if run.ends_line { '\n' } else { ' ' });
            length = end + 1;
        } else if run.ends_line {
            text.push('\n');
            length += 1;
        }
    }
    AnchoredText { text, items }
}
