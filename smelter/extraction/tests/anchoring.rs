//! A page's text, made from the words drawn on it, and where a matrix takes a
//! point.
//!
//! The words are stated here as a reader hands them over: one run for each
//! word, the last word of a line saying that it ends one.

use xynolog::text_offsets::Offsets;
use xynolog::types::{AnchoredText, PdfTextItem};
use xynolog_smelter_extraction::anchoring::anchor_runs;
use xynolog_smelter_extraction::pdf_reader::{Matrix, Run};

/// A word drawn on a line 700 points up the page.
fn word(text: &str) -> Run {
    Run {
        text: text.to_owned(),
        x: 72.0,
        y: 700.0,
        width: 30.0,
        height: 12.0,
        ends_line: false,
    }
}

/// A word drawn on a line 700 points up the page, which ends the line.
fn last(text: &str) -> Run {
    Run {
        ends_line: true,
        ..word(text)
    }
}

/// Each item's offsets, in the items' order.
fn spans(anchored: &AnchoredText) -> Vec<(u64, u64)> {
    anchored
        .items
        .iter()
        .map(|item| (item.start, item.end))
        .collect()
}

/// The stretch of the text each item's offsets select.
fn quoted(anchored: &AnchoredText) -> Vec<&str> {
    let offsets = Offsets::of(&anchored.text);
    anchored
        .items
        .iter()
        .map(|item| {
            let at = |stated| usize::try_from(stated).expect("an item's offset fits in a usize");
            offsets
                .between(at(item.start), at(item.end))
                .expect("an item's offsets are into the text")
        })
        .collect()
}

fn matrix(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> Matrix {
    Matrix { a, b, c, d, e, f }
}

fn two_lines() -> Vec<Run> {
    vec![word("first"), last("line"), word("second"), last("line")]
}

#[test]
fn a_word_is_followed_by_a_space_and_the_last_word_of_a_line_by_a_line_feed() {
    assert_eq!(
        anchor_runs(&two_lines(), 1).text,
        "first line\nsecond line\n"
    );
}

#[test]
fn the_end_of_a_line_is_not_glued_to_the_start_of_the_next() {
    let text = anchor_runs(&[last("text"), word("second")], 1).text;
    assert!(text.contains("text\nsecond"));
    assert!(!text.contains("textsecond"));
}

#[test]
fn each_items_offsets_select_its_word_and_nothing_of_the_separator_after_it() {
    let anchored = anchor_runs(&two_lines(), 1);
    assert_eq!(spans(&anchored), [(0, 5), (6, 10), (11, 17), (18, 22)]);
    assert_eq!(quoted(&anchored), ["first", "line", "second", "line"]);
}

#[test]
fn an_item_has_its_words_place_and_the_page_it_was_asked_for() {
    let drawn = Run {
        text: "known".to_owned(),
        x: 72.0,
        y: 720.0,
        width: 31.5,
        height: 12.0,
        ends_line: false,
    };
    assert_eq!(
        anchor_runs(&[drawn], 3).items,
        [PdfTextItem {
            start: 0,
            end: 5,
            page: 3,
            x: 72.0,
            y: 720.0,
            width: 31.5,
            height: 12.0
        }]
    );
}

#[test]
fn a_run_of_white_space_alone_is_no_word_and_adds_no_space() {
    let anchored = anchor_runs(&[word("a"), word(" "), word(""), word("b")], 1);
    assert_eq!(anchored.text, "a b ");
    assert_eq!(quoted(&anchored), ["a", "b"]);
}

#[test]
fn a_run_of_white_space_that_ends_a_line_leaves_the_line_feed() {
    let anchored = anchor_runs(&[word("a"), last(" "), last("b")], 1);
    assert_eq!(anchored.text, "a \nb\n");
    assert_eq!(spans(&anchored), [(0, 1), (3, 4)]);
}

#[test]
fn a_run_is_written_whole_with_what_white_space_it_has_of_its_own() {
    let anchored = anchor_runs(&[word("to be "), word("or")], 1);
    assert_eq!(anchored.text, "to be  or ");
    assert_eq!(quoted(&anchored), ["to be ", "or"]);
}

#[test]
fn white_space_is_unicodes_property_which_takes_no_information_separator() {
    // No-break, ideographic and next-line spaces are white space; U+001C to U+001F, which Python's
    // `isspace` takes too, are not, so a run of one is a word.
    let anchored = anchor_runs(
        &[
            word("a"),
            word("\u{a0}\u{3000}\u{85}"),
            word("\u{1f}"),
            last("b"),
        ],
        1,
    );
    assert_eq!(anchored.text, "a \u{1f} b\n");
    assert_eq!(quoted(&anchored), ["a", "\u{1f}", "b"]);
}

#[test]
fn offsets_count_code_points() {
    // A character outside the basic plane is one code point, two of a string's units where a
    // string counts in sixteen bits, and four where it counts in bytes of UTF-8.
    let runs = [word("\u{1d538}"), last("bc"), word("\u{1f600}x"), last("d")];
    let anchored = anchor_runs(&runs, 1);
    assert_eq!(anchored.text, "\u{1d538} bc\n\u{1f600}x d\n");
    assert_eq!(spans(&anchored), [(0, 1), (2, 4), (5, 7), (8, 9)]);
    assert_eq!(quoted(&anchored), ["\u{1d538}", "bc", "\u{1f600}x", "d"]);
}

#[test]
fn a_page_that_draws_no_text_has_no_text_and_no_item() {
    assert_eq!(
        anchor_runs(&[], 1),
        AnchoredText {
            text: String::new(),
            items: Vec::new()
        }
    );
}

#[test]
fn a_matrix_that_changes_nothing_leaves_a_point_where_it_is() {
    assert_eq!(
        matrix(1.0, 0.0, 0.0, 1.0, 0.0, 0.0).apply(3.0, 4.0),
        (3.0, 4.0)
    );
}

#[test]
fn a_matrix_takes_a_point_by_all_six_of_its_numbers() {
    // (a*x + c*y + e, b*x + d*y + f), each of the six a different prime: a number put in
    // another's place gives another point.
    let primes = matrix(2.0, 3.0, 5.0, 7.0, 11.0, 13.0);
    assert_eq!(primes.apply(1.0, 1.0), (18.0, 23.0));
    assert_eq!(primes.apply(2.0, 3.0), (30.0, 40.0));
}

#[test]
fn the_matrix_that_places_an_image_takes_its_unit_square_onto_the_rectangle_it_is_drawn_in() {
    let placed = matrix(300.0, 0.0, 0.0, 400.0, 100.0, 200.0);
    assert_eq!(placed.apply(0.0, 0.0), (100.0, 200.0));
    assert_eq!(placed.apply(1.0, 1.0), (400.0, 600.0));
}

#[test]
fn a_matrix_that_turns_a_quarter_takes_the_x_axis_to_the_y_axis() {
    assert_eq!(
        matrix(0.0, 1.0, -1.0, 0.0, 0.0, 0.0).apply(1.0, 0.0),
        (0.0, 1.0)
    );
}
