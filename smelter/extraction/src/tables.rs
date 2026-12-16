//! A page that is a grid of cells: found from where its words are, and
//! written as rows.
//!
//! A PDF has no tables. It has words at places, and read in the order they are
//! drawn a grid's cells run together: a row's values are scattered through the
//! text. So a grid is found from the places, and written a row to a line, each
//! cell beside the next.
//!
//! A page is taken for a grid only where it is a strict one: at least three
//! rows and two columns, every row of as many cells, and every column starting
//! at one place down the page. Prose taken for a grid is scrambled, and a grid
//! taken for prose is only read in the order it was drawn, so what is in doubt
//! is prose.
//!
//! An item here is one word. Two words of one cell are two items a word space
//! apart, and what keeps them one cell is that a word space is narrower than
//! the gap that ends a cell.

use crate::floats::{ascending, greatest, least};
use crate::wire;
use xynolog::text_offsets::Offsets;
use xynolog::types::PdfTextItem;

/// A heading and two rows under it. With fewer, prose set in columns cannot be
/// told from a grid.
const FEWEST_ROWS: usize = 3;

const FEWEST_COLUMNS: usize = 2;

/// How far apart the baselines of two words of one row may be, in heights of
/// the page's text.
const ROW_TOLERANCE: f64 = 0.5;

/// The gap across that ends a cell, in heights of the page's text: two words
/// no further apart than this are one cell.
///
/// A word space is a quarter to a third of a height in most typefaces, and six
/// tenths in one whose characters are all as wide as each other. A gutter
/// between two columns is wider than a height.
const CELL_GAP: f64 = 0.8;

/// The height taken for a page's text where no word of the page states one.
const HEIGHT_WHERE_NONE_IS_STATED: f64 = 12.0;

/// One cell of a grid: its text, and the rectangle around its words, in PDF
/// points from the bottom left of the page.
#[derive(Debug, Clone, PartialEq)]
pub struct TableCell {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A page's words as its rows, from the top: a word within `tolerance` of a
/// row's first word's baseline is of that row.
fn rows(items: &[PdfTextItem], tolerance: f64) -> Vec<Vec<&PdfTextItem>> {
    let mut downward: Vec<&PdfTextItem> = items.iter().collect();
    downward.sort_by(|a, b| ascending(b.y, a.y));
    let mut rows: Vec<Vec<&PdfTextItem>> = Vec::new();
    for item in downward {
        match rows.last_mut() {
            Some(row) if f64::abs(row[0].y - item.y) <= tolerance => row.push(item),
            _ => rows.push(vec![item]),
        }
    }
    rows
}

/// The cell some words are: their texts a space apart, and the rectangle
/// around them all.
fn cell(words: &[&PdfTextItem], text: &Offsets) -> TableCell {
    let x = least(words.iter().map(|word| word.x));
    let y = least(words.iter().map(|word| word.y));
    let right = greatest(words.iter().map(|word| word.x + word.width));
    let top = greatest(words.iter().map(|word| word.y + word.height));
    let said = words
        .iter()
        .map(|word| {
            text.between(wire::offset(word.start), wire::offset(word.end))
                .expect("a word's offsets are into the text it was handed with")
        })
        .collect::<Vec<_>>()
        .join(" ");
    TableCell {
        text: said.trim().to_owned(),
        x,
        y,
        width: right - x,
        height: top - y,
    }
}

/// A row's cells from the left: a word further than `gap` from the end of the
/// word before it begins a cell.
fn cells(row: &[&PdfTextItem], gap: f64, text: &Offsets) -> Vec<TableCell> {
    let mut across = row.to_vec();
    across.sort_by(|a, b| ascending(a.x, b.x));
    let mut cells = Vec::new();
    let mut current: Vec<&PdfTextItem> = Vec::new();
    for item in across {
        if let Some(last) = current.last()
            && item.x - (last.x + last.width) > gap
        {
            cells.push(cell(&current, text));
            current.clear();
        }
        current.push(item);
    }
    if !current.is_empty() {
        cells.push(cell(&current, text));
    }
    cells
}

/// The grid one page's words make: its rows from the top, each as its cells
/// from the left. `None` for a page that is no strict grid.
///
/// `items` are the page's words, and their offsets are into `text`. Distances
/// are measured in heights of the page's text: the height in the middle of
/// its words' heights, the upper of the two where they are even in number.
pub fn detect_table(items: &[PdfTextItem], text: &Offsets) -> Option<Vec<Vec<TableCell>>> {
    if items.is_empty() {
        return None;
    }
    let mut heights: Vec<f64> = items
        .iter()
        .map(|item| item.height)
        .filter(|height| *height > 0.0)
        .collect();
    heights.sort_by(|a, b| ascending(*a, *b));
    let unit = heights
        .get(heights.len() / 2)
        .copied()
        .unwrap_or(HEIGHT_WHERE_NONE_IS_STATED);

    let rows: Vec<Vec<TableCell>> = rows(items, unit * ROW_TOLERANCE)
        .iter()
        .map(|row| cells(row, unit * CELL_GAP, text))
        .collect();
    if rows.len() < FEWEST_ROWS {
        return None;
    }
    let columns = rows[0].len();
    if columns < FEWEST_COLUMNS {
        return None;
    }
    if rows.iter().any(|row| row.len() != columns) {
        return None;
    }
    // A column starts at one place down the page. Left edges more than a
    // height apart are prose that wraps, and no grid.
    for column in 0..columns {
        let lefts = || rows.iter().map(|row| row[column].x);
        if greatest(lefts()) - least(lefts()) > unit {
            return None;
        }
    }
    if rows.iter().flatten().any(|cell| cell.text.is_empty()) {
        return None;
    }
    Some(rows)
}

/// A grid as text, a row to a line, and an item for each cell at the place
/// the cell's words were.
///
/// A row is written `| cell | cell |`, and the first is followed by the line
/// of dashes that makes it a table's heading. `offset` is where the text
/// begins in the document it is put into: the items' offsets are into that
/// document.
pub fn render_table(
    rows: &[Vec<TableCell>],
    page: u64,
    offset: usize,
) -> (String, Vec<PdfTextItem>) {
    let mut text = String::new();
    let mut length = 0;
    let mut items = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        text.push('|');
        length += 1;
        for cell in row {
            let start = offset + length + 1;
            let cell_length = Offsets::of(&cell.text).len();
            let end = start + cell_length;
            text.push(' ');
            text.push_str(&cell.text);
            text.push_str(" |");
            length += cell_length + 3;
            items.push(PdfTextItem {
                start: wire::stated(start),
                end: wire::stated(end),
                page,
                x: cell.x,
                y: cell.y,
                width: cell.width,
                height: cell.height,
            });
        }
        text.push('\n');
        length += 1;
        if index == 0 {
            let dashes = format!("|{}\n", " --- |".repeat(row.len()));
            length += Offsets::of(&dashes).len();
            text.push_str(&dashes);
        }
    }
    (text, items)
}
