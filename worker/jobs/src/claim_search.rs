//! Finding a claim again in the text of a PDF the worker has made.
//!
//! A citation's claim is words of the source the model wrote, and a PDF is
//! anchored by where its words are on a page. So a claim is cited by finding
//! it in the PDF's own text, as the Smelter read it back. That text differs
//! from the source in two ways: lines are broken where the page is, and a word
//! hyphenated at a line's end comes back as its two halves, with no hyphen
//! between them.
//!
//! So a claim is looked for by two searches. The strict one looks for it with
//! white space collapsed on both sides, which bridges a line broken between
//! two words. The break-aware one looks for its characters with a line break
//! allowed between any two of them, which bridges a word broken at a line's
//! end. Every place either finds is a place of the claim.
//!
//! A claim the text has more than once is cited at one place: the one where
//! the compiler says the cited span ended, which the worker asked it when it
//! made the PDF. No place is taken where none is there, so a citation is never
//! anchored in the wrong place.
//!
//! Protocol's `specs/src/annotations/pdf-locate-cases.json` holds the rule,
//! under `claims` and `landing`.

use std::collections::BTreeSet;
use std::ops::Range;

use xynolog::text_offsets::Offsets;
use xynolog::types::{AnchoredText, PdfTextItem};
use xynolog_worker_typst::Landed;

/// How far, in points, a landing may be before the start of the word a place
/// ends in, or after its end, and still be at it.
///
/// The compiler's point and the word's box are measured by two readings of one
/// layout, which agree to within a hundredth of a point. Half a point is no
/// letter's width.
const LANDING_SLACK: f64 = 0.5;

/// Every place `text` has `claim`: the offsets of each place's first
/// character and of the one after its last, in the text's order.
///
/// The claim is looked for with every run of its white space made one space
/// and none at its ends. A claim of nothing is found nowhere. Each search
/// takes every place after the last it took ends, and a place both searches
/// take is one place.
pub fn find_claim_spans(text: &str, claim: &str) -> Vec<Range<u64>> {
    let words: Vec<&str> = claim.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let sought = words.join(" ");
    let mut places: BTreeSet<(usize, usize)> = BTreeSet::new();
    places.extend(with_white_space_collapsed(text, &sought));
    places.extend(with_lines_broken(text, &sought));
    places
        .into_iter()
        .map(|(start, end)| start as u64..end as u64)
        .collect()
}

/// The place of `claim` in `anchored`'s text where the compiler says it ended,
/// or `None` where it is at no place.
///
/// A place is at the landing when the item that holds its last character is on
/// the landed page, that item's baseline is within half its height of the
/// landed `y`, and the landed `x` is within [`LANDING_SLACK`] of the item's
/// stretch along its line. Of the places at it, the one whose end is nearest
/// the landed `x`, an end being placed along its item by the share of the
/// item's characters before it.
pub fn find_landed_claim(
    anchored: &AnchoredText,
    claim: &str,
    landed: &Landed,
) -> Option<Range<u64>> {
    find_claim_spans(&anchored.text, claim)
        .into_iter()
        .filter_map(|place| {
            let item = holding(&anchored.items, place.end - 1)?;
            let at = item.page == landed.page
                && (item.y - landed.y).abs() <= item.height / 2.0
                && item.x - LANDING_SLACK <= landed.x
                && landed.x <= item.x + item.width + LANDING_SLACK;
            let before = (place.end - item.start) as f64 / (item.end - item.start) as f64;
            let off = (item.x + item.width * before - landed.x).abs();
            at.then_some((off, place))
        })
        .min_by(|(off, _), (other, _)| off.total_cmp(other))
        .map(|(_, place)| place)
}

/// The item whose stretch of the text holds the character at `offset`, or
/// `None` where none does.
fn holding(items: &[PdfTextItem], offset: u64) -> Option<&PdfTextItem> {
    items
        .iter()
        .find(|item| (item.start..item.end).contains(&offset))
}

/// The strict search: `sought` in `text` with each run of its white space made
/// one space.
fn with_white_space_collapsed(text: &str, sought: &str) -> Vec<(usize, usize)> {
    // The collapsed text, and the offset in `text` each of its characters came from: a space's is its run's first.
    let mut collapsed = String::new();
    let mut came_from = Vec::new();
    for (offset, character) in text.chars().enumerate() {
        if !character.is_whitespace() {
            collapsed.push(character);
            came_from.push(offset);
        } else if !collapsed.ends_with(' ') {
            collapsed.push(' ');
            came_from.push(offset);
        }
    }
    let offsets = Offsets::of(&collapsed);
    let offset_at = |index| {
        offsets
            .offset_at(index)
            .expect("a place found in a text starts and ends at a character")
    };
    collapsed
        .match_indices(sought)
        .map(|(index, found)| {
            let last = offset_at(index + found.len()) - 1;
            (came_from[offset_at(index)], came_from[last] + 1)
        })
        .collect()
}

/// What may stand between two characters of a claim: nothing, or a line break
/// with at most one space on either side of it.
const BREAKS: [&str; 5] = ["", "\n", " \n", "\n ", " \n "];

/// The break-aware search: the characters of `sought` in `text`, with a break
/// between any two of them, and each space of it found as one space or as the
/// break of a line that ends where the space would be. A space is never passed
/// over for nothing, so `abc` is not found in `a b c`.
fn with_lines_broken(text: &str, sought: &str) -> Vec<(usize, usize)> {
    let offsets = Offsets::of(text);
    let offset_at = |index| {
        offsets
            .offset_at(index)
            .expect("a place found in a text starts and ends at a character")
    };
    let mut places = Vec::new();
    let mut from = 0;
    while let Some(character) = text[from..].chars().next() {
        match after_broken(&text[from..], sought) {
            Some(after) => {
                let end = text.len() - after.len();
                places.push((offset_at(from), offset_at(end)));
                from = end;
            }
            None => from += character.len_utf8(),
        }
    }
    places
}

/// What is after `sought` in `text`, where `text` begins with it, its lines
/// broken anywhere.
fn after_broken<'t>(text: &'t str, sought: &str) -> Option<&'t str> {
    let mut characters = sought.chars();
    let mut rest = text.strip_prefix(characters.next()?)?;
    let mut spaced = false;
    for character in characters {
        if character == ' ' {
            spaced = true;
            continue;
        }
        // No character of a claim but its spaces is one a break is made of, so all that stands before the next of them
        // is the break.
        let after = rest.trim_start_matches([' ', '\n']);
        let between = &rest[..rest.len() - after.len()];
        if !may_stand_between(between, spaced) {
            return None;
        }
        rest = after.strip_prefix(character)?;
        spaced = false;
    }
    Some(rest)
}

/// Whether `between` may stand between two characters of a claim that follow
/// each other, or, `spaced`, that have a space between them: the space may have
/// a break on either side of it.
fn may_stand_between(between: &str, spaced: bool) -> bool {
    if !spaced {
        return BREAKS.contains(&between);
    }
    BREAKS.iter().any(|before| {
        between
            .strip_prefix(before)
            .and_then(|rest| rest.strip_prefix([' ', '\n']))
            .is_some_and(|after| BREAKS.contains(&after))
    })
}
