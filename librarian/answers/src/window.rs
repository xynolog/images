//! The text around a selection: what an annotation's target selects of a
//! text, and the text on either side of it.
//!
//! A Librarian cuts a text around an annotation in two places, a gathered
//! context and an annotation's summary. The cut is one, and so is the rule
//! for where (Protocol's `specs/src/librarian/window-cases.json`).

use std::fmt;

use xynolog::annotations::{reconcile, target_selector, text_quote_selector};
use xynolog::text_offsets::Offsets;
use xynolog::types::{Annotation, AnnotationSelector, QuotedText, Selector, TextSpan};

/// The least window a gather takes.
pub const LEAST_WINDOW: u64 = 100;

/// The largest window a gather takes.
pub const LARGEST_WINDOW: u64 = 5000;

/// A gather's window is less than `LEAST_WINDOW` or more than
/// `LARGEST_WINDOW`: nothing is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRefused;

impl fmt::Display for WindowRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "contextWindow must be between {LEAST_WINDOW} and {LARGEST_WINDOW}"
        )
    }
}

impl std::error::Error for WindowRefused {}

/// No selector of an annotation's target places it in the text, and the cut
/// asked for cannot be made without a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unplaced;

impl fmt::Display for Unplaced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("No selector of the annotation's target places it in the text")
    }
}

impl std::error::Error for Unplaced {}

/// A selection of a text, and the text on either side of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub before: String,
    pub selected: String,
    pub after: String,
}

/// Refuse a gather's window that is out of bounds. A gather asks this before
/// it reads anything, and it is the one place that says what the bounds are.
pub fn refuse_window_out_of_bounds(window: u64) -> Result<(), WindowRefused> {
    if (LEAST_WINDOW..=LARGEST_WINDOW).contains(&window) {
        Ok(())
    } else {
        Err(WindowRefused)
    }
}

/// The span of `text` from `start` to `end`, with at most `before` of the
/// text before it and `after` of the text after it. An offset past the end
/// of the text is its end, and a span that ends before it starts selects
/// nothing.
pub fn text_around(text: &str, start: u64, end: u64, before: u64, after: u64) -> Window {
    let offsets = Offsets::of(text);
    let length = offsets.len();
    let within = |offset: u64| usize::try_from(offset).map_or(length, |offset| offset.min(length));
    let cut = |from: usize, to: usize| offsets.between(from, to).unwrap_or_default().to_owned();
    let (first, last) = (within(start), within(end));
    Window {
        before: cut(first.saturating_sub(within(before)), first),
        selected: cut(first, last),
        after: cut(last, last.saturating_add(within(after)).min(length)),
    }
}

/// The two offsets of what an annotation's target selects of `text`. `None`
/// where no selector places it.
///
/// The first position selector the target states is the place, wherever
/// among its selectors it is. A target with none is placed by its first
/// quote selector, found in the text as a quote is found everywhere.
fn placed(annotation: &Annotation, text: &str) -> Option<(u64, u64)> {
    let stated = target_selector(&annotation.target)?;
    let selectors = match stated {
        AnnotationSelector::Selector(one) => std::slice::from_ref(one),
        AnnotationSelector::List(several) => several,
    };
    let position = selectors.iter().find_map(|selector| match selector {
        Selector::TextPositionSelector(position) => Some((position.start, position.end)),
        _ => None,
    });
    if position.is_some() {
        return position;
    }
    let quote = text_quote_selector(stated)?;
    let quoted = QuotedText {
        exact: quote.exact.clone(),
        prefix: quote.prefix.clone(),
        suffix: quote.suffix.clone(),
    };
    let found = TextSpan::from(reconcile(text, &quoted)?);
    Some((found.start, found.end))
}

/// What a gather cuts of `text` around an annotation: the selection, and
/// `window` on each side of it. `None` where no selector of the target
/// places the annotation in the text.
pub fn selection_of(
    annotation: &Annotation,
    text: &str,
    window: u64,
) -> Result<Option<Window>, WindowRefused> {
    refuse_window_out_of_bounds(window)?;
    Ok(placed(annotation, text).map(|(start, end)| text_around(text, start, end, window, window)))
}

/// What a summary cuts of `text` around an annotation: what its target
/// selects, with a window of its own on each side. A summary is of a
/// passage, so an annotation nothing places has none.
pub fn annotation_context(
    annotation: &Annotation,
    text: &str,
    before: u64,
    after: u64,
) -> Result<Window, Unplaced> {
    let (start, end) = placed(annotation, text).ok_or(Unplaced)?;
    Ok(text_around(text, start, end, before, after))
}
