//! The text of an image an engine read, and where each word of it is on the
//! page.
//!
//! An engine's builds read the same pixels differently, so nothing here is read
//! from pixels: what an engine hands over is stated, and what is held is what
//! is made of it. A word's offsets are the part that must not slip: a span is
//! anchored by them, and one that is a character out selects other text.

use xynolog::types::PdfTextItem;
use xynolog_smelter_extraction::ocr_engine::{OcrLine, OcrParagraph, OcrRead, OcrWord, Rect};
use xynolog_smelter_extraction::ocr_text::{ImageText, ReadWord, assemble, place};
use xynolog_smelter_extraction::offsets::{Offsets, code_points};
use xynolog_smelter_extraction::pdf_reader::Matrix;

/// The matrix that places an image over the whole of a US Letter page.
const WHOLE_PAGE: Matrix = Matrix {
    a: 612.0,
    b: 0.0,
    c: 0.0,
    d: 792.0,
    e: 0.0,
    f: 0.0,
};

fn matrix(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> Matrix {
    Matrix { a, b, c, d, e, f }
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
    Rect { x0, y0, x1, y1 }
}

/// A word an engine read, 8 pixels wide for each of its characters.
fn read_word(text: &str, x0: f64) -> OcrWord {
    OcrWord {
        text: text.to_owned(),
        confidence: 90.0,
        rect: rect(x0, 10.0, x0 + code_points(text) as f64 * 8.0, 26.0),
    }
}

/// A line an engine read: its words 60 pixels apart, from 20.
fn read_line(words: &[&str]) -> OcrLine {
    OcrLine {
        rect: rect(20.0, 10.0, 400.0, 26.0),
        words: words
            .iter()
            .enumerate()
            .map(|(at, each)| read_word(each, 20.0 + at as f64 * 60.0))
            .collect(),
    }
}

/// What an engine read: paragraphs of lines of words.
fn read_of(paragraphs: &[&[&[&str]]]) -> OcrRead {
    OcrRead {
        paragraphs: paragraphs
            .iter()
            .map(|lines| OcrParagraph {
                lines: lines.iter().map(|words| read_line(words)).collect(),
            })
            .collect(),
    }
}

/// One paragraph of one line.
fn one_line(line: OcrLine) -> OcrRead {
    OcrRead {
        paragraphs: vec![OcrParagraph { lines: vec![line] }],
    }
}

/// The stretch of the text each word's offsets select.
fn quoted(found: &ImageText) -> Vec<&str> {
    let offsets = Offsets::of(&found.text);
    found
        .words
        .iter()
        .map(|word| {
            offsets
                .between(word.start, word.end)
                .expect("a word's offsets are into the text")
        })
        .collect()
}

/// A word of an image's text, one character long, with the rectangle it has
/// in the image.
fn boxed(x0: f64, y0: f64, x1: f64, y1: f64) -> ReadWord {
    spanned(x0, y0, x1, y1, 0, 1)
}

/// A word of an image's text, with the rectangle it has in the image and the
/// stretch of the text it is.
fn spanned(x0: f64, y0: f64, x1: f64, y1: f64, start: u64, end: u64) -> ReadWord {
    ReadWord {
        text: "x".repeat((end - start) as usize),
        start,
        end,
        rect: rect(x0, y0, x1, y1),
        confidence: 90.0,
    }
}

fn item(page: u64, x: f64, y: f64, width: f64, height: f64) -> PdfTextItem {
    PdfTextItem {
        start: 0,
        end: 1,
        page,
        x,
        y,
        width,
        height,
    }
}

// ── The text of an image ───────────────────────────────────────────────

#[test]
fn words_are_a_space_apart_and_lines_a_line_feed_apart() {
    assert_eq!(
        assemble(&read_of(&[&[&["the", "quick"], &["brown", "fox"]]])).text,
        "the quick\nbrown fox"
    );
}

#[test]
fn an_empty_line_is_between_two_paragraphs() {
    assert_eq!(
        assemble(&read_of(&[&[&["first"]], &[&["second"]]])).text,
        "first\n\nsecond"
    );
}

#[test]
fn every_words_offsets_select_that_word() {
    let found = assemble(&read_of(&[
        &[&["the", "quick"], &["brown", "fox"]],
        &[&["jumps"]],
    ]));
    let texts: Vec<&str> = found.words.iter().map(|word| word.text.as_str()).collect();
    assert_eq!(texts, ["the", "quick", "brown", "fox", "jumps"]);
    assert_eq!(quoted(&found), ["the", "quick", "brown", "fox", "jumps"]);
}

#[test]
fn a_words_offsets_count_code_points() {
    let found = assemble(&read_of(&[&[&["\u{1d538}", "bc"], &["\u{1f600}x", "d"]]]));
    assert_eq!(found.text, "\u{1d538} bc\n\u{1f600}x d");
    let spans: Vec<(u64, u64)> = found
        .words
        .iter()
        .map(|word| (word.start, word.end))
        .collect();
    assert_eq!(spans, [(0, 1), (2, 4), (5, 7), (8, 9)]);
    assert_eq!(quoted(&found), ["\u{1d538}", "bc", "\u{1f600}x", "d"]);
}

#[test]
fn a_word_keeps_how_sure_the_engine_was_of_it_and_its_extent_across() {
    let found = assemble(&read_of(&[&[&["alpha"]]]));
    assert_eq!(
        found.words,
        [ReadWord {
            text: "alpha".to_owned(),
            start: 0,
            end: 5,
            rect: rect(20.0, 10.0, 60.0, 26.0),
            confidence: 90.0
        }]
    );
}

#[test]
fn a_word_of_white_space_alone_is_no_word_and_moves_no_offset() {
    let found = assemble(&read_of(&[&[&["real", "   ", "words"]]]));
    assert_eq!(found.text, "real words");
    assert_eq!(quoted(&found), ["real", "words"]);
}

#[test]
fn white_space_at_a_words_ends_is_not_of_the_word() {
    let found = assemble(&read_of(&[&[&[" padded ", "next"]]]));
    assert_eq!(found.text, "padded next");
    assert_eq!(quoted(&found), ["padded", "next"]);
}

#[test]
fn white_space_is_unicodes_property_which_takes_no_information_separator() {
    // No-break and ideographic spaces are taken from a word's ends; U+001C to U+001F, which
    // Python's `strip` takes too, are kept, and a word of one alone is a word.
    let found = assemble(&read_of(&[&[&[
        "\u{a0}padded\u{3000}",
        "\u{1c}",
        "next\u{1f}",
    ]]]));
    assert_eq!(found.text, "padded \u{1c} next\u{1f}");
    assert_eq!(quoted(&found), ["padded", "\u{1c}", "next\u{1f}"]);
}

#[test]
fn a_paragraph_with_no_word_in_it_leaves_its_empty_line_and_the_words_after_it_are_still_selected()
{
    let found = assemble(&read_of(&[&[&["first"]], &[&[" "]], &[&["second"]]]));
    assert_eq!(found.text, "first\n\n\nsecond");
    assert_eq!(quoted(&found), ["first", "second"]);
}

#[test]
fn an_image_nothing_was_read_from_has_no_text_and_no_word() {
    let nothing = ImageText {
        text: String::new(),
        words: Vec::new(),
    };
    assert_eq!(assemble(&OcrRead::default()), nothing);
    assert_eq!(assemble(&read_of(&[&[&[" "]]])), nothing);
}

#[test]
fn the_words_of_a_line_have_the_lines_top_and_bottom_and_their_own_left_and_right() {
    // A rectangle hugs its glyphs: "page" reaches lower than "the". Each takes the line's extent
    // up and down, so that the two are known for one line by where they are.
    let line = OcrLine {
        rect: rect(20.0, 10.0, 300.0, 30.0),
        words: vec![
            OcrWord {
                text: "the".to_owned(),
                confidence: 90.0,
                rect: rect(20.0, 12.0, 60.0, 24.0),
            },
            OcrWord {
                text: "page".to_owned(),
                confidence: 90.0,
                rect: rect(70.0, 12.0, 130.0, 30.0),
            },
        ],
    };
    let found = assemble(&one_line(line));
    let down: Vec<(f64, f64)> = found
        .words
        .iter()
        .map(|word| (word.rect.y0, word.rect.y1))
        .collect();
    let across: Vec<(f64, f64)> = found
        .words
        .iter()
        .map(|word| (word.rect.x0, word.rect.x1))
        .collect();
    assert_eq!(down, [(10.0, 30.0), (10.0, 30.0)]);
    assert_eq!(across, [(20.0, 60.0), (70.0, 130.0)]);
}

// ── Where a word is on its page ────────────────────────────────────────

#[test]
fn a_word_at_the_top_of_an_image_is_high_on_the_page() {
    // A pixel's y runs down from the top, and a page's runs up from the bottom.
    let items = place(&[boxed(0.0, 0.0, 50.0, 50.0)], 100, 100, &WHOLE_PAGE, 1, 0);
    assert_eq!(items, [item(1, 0.0, 396.0, 306.0, 396.0)]);
}

#[test]
fn a_word_at_the_bottom_right_of_an_image_is_at_the_bottom_right_of_the_page() {
    let items = place(
        &[boxed(50.0, 50.0, 100.0, 100.0)],
        100,
        100,
        &WHOLE_PAGE,
        1,
        0,
    );
    assert_eq!(items, [item(1, 306.0, 0.0, 306.0, 396.0)]);
}

#[test]
fn an_image_drawn_small_and_away_from_the_corner_places_its_words_where_it_is_drawn() {
    // The image is 300 by 400 points from (100, 200), and the word is the whole of it.
    let placed = matrix(300.0, 0.0, 0.0, 400.0, 100.0, 200.0);
    let items = place(&[boxed(0.0, 0.0, 100.0, 100.0)], 100, 100, &placed, 2, 0);
    assert_eq!(items, [item(2, 100.0, 200.0, 300.0, 400.0)]);
}

#[test]
fn a_box_is_measured_by_the_images_own_width_and_height() {
    // The same rectangle in an image twice as wide and four times as high is half as wide on the
    // page, and a quarter as high.
    let items = place(&[boxed(0.0, 0.0, 50.0, 50.0)], 200, 400, &WHOLE_PAGE, 1, 0);
    assert_eq!(items, [item(1, 0.0, 693.0, 153.0, 99.0)]);
}

#[test]
fn a_words_offsets_are_moved_by_where_the_images_text_begins() {
    let words = [
        spanned(0.0, 0.0, 10.0, 10.0, 0, 5),
        spanned(20.0, 0.0, 30.0, 10.0, 6, 10),
    ];
    let items = place(&words, 100, 100, &WHOLE_PAGE, 1, 1000);
    let spans: Vec<(u64, u64)> = items.iter().map(|item| (item.start, item.end)).collect();
    assert_eq!(spans, [(1000, 1005), (1006, 1010)]);
}

#[test]
fn an_image_placed_upside_down_still_gives_a_rectangle_from_its_least_corner() {
    let mirrored = matrix(612.0, 0.0, 0.0, -792.0, 0.0, 792.0);
    let items = place(&[boxed(0.0, 0.0, 50.0, 50.0)], 100, 100, &mirrored, 1, 0);
    assert_eq!(items, [item(1, 0.0, 0.0, 306.0, 396.0)]);
}

#[test]
fn an_image_turned_a_quarter_places_a_word_by_the_matrix_and_by_no_case_of_its_own() {
    // The unit square's x axis runs up the page and its y axis runs to the left: the image's top
    // left is the page's bottom left.
    let turned = matrix(0.0, 792.0, -612.0, 0.0, 612.0, 0.0);
    let items = place(&[boxed(0.0, 0.0, 50.0, 50.0)], 100, 100, &turned, 1, 0);
    assert_eq!(items, [item(1, 0.0, 0.0, 306.0, 396.0)]);
}

#[test]
fn an_image_of_no_width_or_no_height_places_nothing() {
    assert!(place(&[boxed(0.0, 0.0, 1.0, 1.0)], 0, 100, &WHOLE_PAGE, 1, 0).is_empty());
    assert!(place(&[boxed(0.0, 0.0, 1.0, 1.0)], 100, 0, &WHOLE_PAGE, 1, 0).is_empty());
}

#[test]
fn the_words_of_a_line_read_from_pixels_are_placed_on_one_baseline() {
    let line = OcrLine {
        rect: rect(10.0, 25.0, 90.0, 50.0),
        words: vec![
            OcrWord {
                text: "the".to_owned(),
                confidence: 90.0,
                rect: rect(10.0, 30.0, 40.0, 45.0),
            },
            OcrWord {
                text: "page".to_owned(),
                confidence: 90.0,
                rect: rect(50.0, 30.0, 90.0, 50.0),
            },
        ],
    };
    let found = assemble(&one_line(line));
    let items = place(&found.words, 100, 100, &WHOLE_PAGE, 1, 0);
    // The line is from a quarter to a half of the way down the image: from 396 to 594 points up
    // the page.
    let placed: Vec<(f64, f64)> = items.iter().map(|item| (item.y, item.height)).collect();
    assert_eq!(placed, [(396.0, 198.0), (396.0, 198.0)]);
}
