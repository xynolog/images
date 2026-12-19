//! The two ends of a text, by a count of its code points.

/// The first `most` code points of a text, or all of one that has no more.
pub(crate) fn first(text: &str, most: usize) -> &str {
    text.char_indices()
        .nth(most)
        .map_or(text, |(end, _)| &text[..end])
}

/// The last `most` code points of a text, or all of one that has no more.
pub(crate) fn last(text: &str, most: usize) -> &str {
    let before = text.chars().count().saturating_sub(most);
    text.char_indices()
        .nth(before)
        .map_or("", |(start, _)| &text[start..])
}
