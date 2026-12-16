//! A page that is a grid: found from where its words are, and written as rows.
//!
//! A reader hands over one run for each word, so a cell of two words is two
//! runs a word space apart. Most pages here are stated that way, as runs, and
//! made into a page's text and items by the rule every page's are
//! (`anchor_runs`): what holds a cell together, and what keeps prose from being
//! taken for a grid, is held on the pieces a reader gives.

use xynolog::text_offsets::Offsets;
use xynolog::types::PdfTextItem;
use xynolog_smelter_extraction::anchoring::anchor_runs;
use xynolog_smelter_extraction::pdf_reader::Run;
use xynolog_smelter_extraction::tables::{TableCell, detect_table, render_table};

/// The gap between two words of one cell: a quarter of the height of 12-point
/// text.
const WORD_SPACE: f64 = 3.0;

/// How far apart the baselines of a grid's rows are drawn.
const LEADING: f64 = 24.0;

const OUTCOMES: [[&str; 3]; 4] = [
    ["Treatment", "Responders", "p-value"],
    ["Drug A", "12%", "0.03"],
    ["Drug B", "9%", "0.21"],
    ["Placebo", "4%", "0.88"],
];

const COLUMNS: [f64; 3] = [72.0, 250.0, 420.0];

/// A word drawn at a place.
fn word(text: &str, x: f64, y: f64, width: f64, height: f64) -> Run {
    Run {
        text: text.to_owned(),
        x,
        y,
        width,
        height,
        ends_line: false,
    }
}

/// A word drawn at a place, 30 wide and 12 high.
fn word_at(text: &str, x: f64, y: f64) -> Run {
    word(text, x, y, 30.0, 12.0)
}

/// A word 30 wide, drawn at a place with the height given.
fn high(text: &str, x: f64, y: f64, height: f64) -> Run {
    word(text, x, y, 30.0, height)
}

/// The words of one cell drawn from `x`, 12 high: each half its height wide
/// for each of its characters, and a word space from the last.
fn cell(text: &str, x: f64, y: f64) -> Vec<Run> {
    let height = 12.0;
    let mut runs = Vec::new();
    let mut at = x;
    for each in text.split_whitespace() {
        let width = height / 2.0 * Offsets::of(each).len() as f64;
        runs.push(word(each, at, y, width, height));
        at += width + WORD_SPACE;
    }
    runs
}

/// A grid drawn row by row from 720 points up the page, each row's cells at
/// the columns' places.
fn grid<R: AsRef<[&'static str]>>(rows: &[R], columns: &[f64]) -> Vec<Run> {
    grid_from(rows, columns, 720.0)
}

/// A grid drawn row by row from `top`, each row's cells at the columns'
/// places.
fn grid_from<R: AsRef<[&'static str]>>(rows: &[R], columns: &[f64], top: f64) -> Vec<Run> {
    let mut runs = Vec::new();
    for (down, row) in rows.iter().enumerate() {
        let row = row.as_ref();
        assert_eq!(
            row.len(),
            columns.len(),
            "a row states a cell for each column"
        );
        for (stated, x) in row.iter().zip(columns) {
            runs.extend(cell(stated, *x, top - down as f64 * LEADING));
        }
    }
    runs
}

/// The grid found on a page that draws `runs`.
fn found(runs: &[Run]) -> Option<Vec<Vec<TableCell>>> {
    let anchored = anchor_runs(runs, 1);
    detect_table(&anchored.items, &Offsets::of(&anchored.text))
}

/// The text of each cell of the grid found on a page that draws `runs`, row
/// by row.
fn texts(runs: &[Run]) -> Option<Vec<Vec<String>>> {
    found(runs).map(|rows| {
        rows.into_iter()
            .map(|row| row.into_iter().map(|each| each.text).collect())
            .collect()
    })
}

/// The text of each cell of the grid found on a page that draws `runs`, which
/// is one.
fn grid_texts(runs: &[Run]) -> Vec<Vec<String>> {
    texts(runs).expect("the page is a grid")
}

// ── Finding a grid ─────────────────────────────────────────────────────

#[test]
fn a_grid_is_found_as_its_rows_from_the_top_and_each_rows_cells_from_the_left() {
    assert_eq!(grid_texts(&grid(&OUTCOMES, &COLUMNS)), OUTCOMES);
}

#[test]
fn the_order_the_words_are_drawn_in_does_not_change_the_grid() {
    // Column by column, from the bottom: what was drawn last is read first.
    let mut runs = grid(&OUTCOMES, &COLUMNS);
    runs.reverse();
    assert_eq!(grid_texts(&runs), OUTCOMES);
}

#[test]
fn two_words_a_word_space_apart_are_one_cell_with_the_rectangle_around_both() {
    let rows = found(&grid(&OUTCOMES, &COLUMNS)).expect("the page is a grid");
    // "Drug" is 24 points from 72, and "A" is 6 points from 99.
    assert_eq!(
        rows[1][0],
        TableCell {
            text: "Drug A".to_owned(),
            x: 72.0,
            y: 696.0,
            width: 33.0,
            height: 12.0
        }
    );
}

#[test]
fn a_word_no_further_than_eight_tenths_of_a_height_from_the_last_is_of_its_cell_and_one_further_begins_a_cell()
 {
    /// Three rows of words 10 high: one that ends 100 across, one `gap` after
    /// it, and one far to the right.
    fn page(gap: f64) -> Vec<Run> {
        let mut runs = Vec::new();
        for y in [700.0, 680.0, 660.0] {
            runs.extend([
                high("a", 70.0, y, 10.0),
                high("b", 100.0 + gap, y, 10.0),
                high("c", 300.0, y, 10.0),
            ]);
        }
        runs
    }

    assert_eq!(grid_texts(&page(8.0)), [["a b", "c"]; 3]);
    assert_eq!(grid_texts(&page(8.5)), [["a", "b", "c"]; 3]);
}

#[test]
fn words_within_half_a_height_of_a_rows_first_baseline_are_of_that_row() {
    /// Three rows of two cells, the second cell's baseline `raised` above the
    /// first's.
    fn page(raised: f64) -> Vec<Run> {
        let mut runs = Vec::new();
        for y in [700.0, 660.0, 620.0] {
            runs.extend([
                word_at("left", 72.0, y),
                word_at("right", 300.0, y + raised),
            ]);
        }
        runs
    }

    assert_eq!(grid_texts(&page(6.0)), [["left", "right"]; 3]);
    // Seven points is more than half of twelve: six rows of one cell, which is no grid.
    assert_eq!(texts(&page(7.0)), None);
}

#[test]
fn a_page_whose_words_state_no_height_is_measured_as_text_12_high() {
    fn page(gap: f64) -> Vec<Run> {
        let mut runs = Vec::new();
        for y in [700.0, 680.0, 660.0] {
            runs.extend([
                high("a", 70.0, y, 0.0),
                high("b", 100.0 + gap, y, 0.0),
                high("c", 300.0, y, 0.0),
            ]);
        }
        runs
    }

    assert_eq!(grid_texts(&page(9.0)), [["a b", "c"]; 3]);
    assert_eq!(grid_texts(&page(10.0)), [["a", "b", "c"]; 3]);
}

#[test]
fn the_height_a_page_is_measured_by_is_the_one_in_the_middle_of_its_words_heights() {
    // Six words 10 high and three 40 high: the height is 10, and a gap of 9 ends a cell. By the
    // mean, 20, it would not.
    let mut runs = Vec::new();
    for y in [700.0, 600.0, 500.0] {
        runs.extend([
            high("a", 70.0, y, 10.0),
            high("b", 109.0, y, 10.0),
            high("c", 300.0, y, 40.0),
        ]);
    }
    assert_eq!(grid_texts(&runs), [["a", "b", "c"]; 3]);
}

// ── What is no grid ────────────────────────────────────────────────────

#[test]
fn lines_of_prose_are_no_grid() {
    let lines = [
        "first line of text",
        "second line of text",
        "third line of text",
    ];
    let prose: Vec<Run> = lines
        .iter()
        .enumerate()
        .flat_map(|(down, stated)| cell(stated, 72.0, 720.0 - 20.0 * down as f64))
        .collect();
    assert_eq!(found(&prose), None);
}

#[test]
fn two_rows_are_no_grid() {
    // Two columns of prose, two lines long: with fewer than three rows nothing tells them from a
    // grid.
    let columns = [
        ["left column line one", "right column line one"],
        ["left column line two", "right column line two"],
    ];
    assert_eq!(found(&grid(&columns, &[72.0, 320.0])), None);
}

#[test]
fn rows_of_unlike_numbers_of_cells_are_no_grid() {
    let mut ragged = grid(&OUTCOMES[..3], &COLUMNS);
    ragged.extend(cell("A note under the rows", 72.0, 600.0));
    assert_eq!(found(&ragged), None);
}

#[test]
fn a_column_whose_cells_start_more_than_a_height_apart_is_no_column() {
    let rows = [["one", "two"], ["three", "four"], ["five", "six"]];
    for (indent, is_grid) in [(12.0, true), (12.5, false)] {
        let mut runs = grid(&rows[..2], &[72.0, 300.0]);
        runs.extend(grid_from(&rows[2..], &[72.0, 300.0 + indent], 672.0));
        assert_eq!(
            found(&runs).is_some(),
            is_grid,
            "a column indented {indent}"
        );
    }
}

#[test]
fn a_page_with_no_word_is_no_grid() {
    assert_eq!(detect_table(&[], &Offsets::of("")), None);
}

#[test]
fn a_cells_white_space_is_unicodes_property_which_takes_no_information_separator() {
    // A no-break space is taken from a cell's end; U+001F, which Python's `strip` takes too, is
    // kept.
    let runs = [
        word_at("\u{1f}Arm\u{a0}", 72.0, 700.0),
        word_at("Dose", 200.0, 700.0),
        word_at("A", 72.0, 680.0),
        word_at("5mg", 200.0, 680.0),
        word_at("B", 72.0, 660.0),
        word_at("7mg", 200.0, 660.0),
    ];
    assert_eq!(
        grid_texts(&runs),
        [["\u{1f}Arm", "Dose"], ["A", "5mg"], ["B", "7mg"]]
    );
}

#[test]
fn each_cell_is_read_at_its_words_offsets_after_characters_outside_the_basic_plane() {
    let text = "\u{1f600} Arm Dose\n\u{1d538}x 5mg\nB 7mg\n";

    fn at(start: u64, end: u64, x: f64, y: f64) -> PdfTextItem {
        PdfTextItem {
            start,
            end,
            page: 1,
            x,
            y,
            width: 30.0,
            height: 12.0,
        }
    }

    let items = [
        at(2, 5, 72.0, 700.0),
        at(6, 10, 200.0, 700.0),
        at(11, 13, 72.0, 680.0),
        at(14, 17, 200.0, 680.0),
        at(18, 19, 72.0, 660.0),
        at(20, 23, 200.0, 660.0),
    ];
    let rows = detect_table(&items, &Offsets::of(text)).expect("the page is a grid");
    let texts: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.iter().map(|each| each.text.as_str()).collect())
        .collect();
    assert_eq!(
        texts,
        [["Arm", "Dose"], ["\u{1d538}x", "5mg"], ["B", "7mg"]]
    );
}

// ── Writing a grid as rows ─────────────────────────────────────────────

#[test]
fn a_grid_is_written_a_row_to_a_line_with_a_line_of_dashes_under_the_first() {
    let rows = found(&grid(&OUTCOMES, &COLUMNS)).expect("the page is a grid");
    let (text, _) = render_table(&rows, 1, 0);
    assert_eq!(
        text,
        "| Treatment | Responders | p-value |\n\
         | --- | --- | --- |\n\
         | Drug A | 12% | 0.03 |\n\
         | Drug B | 9% | 0.21 |\n\
         | Placebo | 4% | 0.88 |\n"
    );
}

#[test]
fn each_cell_is_anchored_in_code_points_from_where_the_table_is_put() {
    fn stated(text: &str, x: f64, y: f64) -> TableCell {
        TableCell {
            text: text.to_owned(),
            x,
            y,
            width: 30.0,
            height: 12.0,
        }
    }

    let rows = vec![
        vec![
            stated("\u{1d538}rm", 72.0, 700.0),
            stated("Dose", 200.0, 700.0),
        ],
        vec![
            stated("\u{1f600}", 72.0, 680.0),
            stated("5 mg", 200.0, 680.0),
        ],
        vec![stated("B", 72.0, 660.0), stated("7 mg", 200.0, 660.0)],
    ];
    let (text, items) = render_table(&rows, 3, 10);

    assert_eq!(
        text,
        "| \u{1d538}rm | Dose |\n| --- | --- |\n| \u{1f600} | 5 mg |\n| B | 7 mg |\n"
    );
    let spans: Vec<(u64, u64)> = items.iter().map(|item| (item.start, item.end)).collect();
    assert_eq!(
        spans,
        [(12, 15), (18, 22), (41, 42), (45, 49), (54, 55), (58, 62)]
    );
    assert!(items.iter().all(|item| item.page == 3));
    // Ten code points come before the table where it is put, so each cell is ten earlier in the
    // table's own text.
    let offsets = Offsets::of(&text);
    let quoted: Vec<&str> = items
        .iter()
        .map(|item| {
            let at = |stated| usize::try_from(stated).expect("a cell's offset fits in a usize");
            offsets
                .between(at(item.start - 10), at(item.end - 10))
                .expect("a cell's offsets are into the table")
        })
        .collect();
    let cells: Vec<&str> = rows
        .iter()
        .flatten()
        .map(|each| each.text.as_str())
        .collect();
    assert_eq!(quoted, cells);
}

#[test]
fn a_cells_item_has_the_cells_rectangle() {
    let only = TableCell {
        text: "Drug A".to_owned(),
        x: 72.0,
        y: 696.0,
        width: 33.0,
        height: 12.0,
    };
    let (_, items) = render_table(&[vec![only]], 2, 0);
    assert_eq!(
        items,
        [PdfTextItem {
            start: 2,
            end: 8,
            page: 2,
            x: 72.0,
            y: 696.0,
            width: 33.0,
            height: 12.0
        }]
    );
}
