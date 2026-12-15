//! Where an offset into a text meets a Rust string.
//!
//! An offset counts Unicode code points from the start of the text, on the
//! wire, in the record and in every store. A `&str` is indexed in bytes of
//! UTF-8, where a character is one to four. Every offset the Smelter writes
//! is a count of what came before it, made here, and every stretch of a text
//! it reads at two offsets is read here. protocol/specs/src/text/offset-cases.json
//! holds both.

/// How many code points a text is.
pub fn code_points(text: &str) -> u64 {
    text.chars().count() as u64
}

/// A text, read at its offsets.
pub struct Offsets<'t> {
    text: &'t str,
    /// The index each code point of the text starts at, and after them the
    /// text's length in bytes: the index of each offset, in the offsets' order.
    starts: Vec<usize>,
}

impl<'t> Offsets<'t> {
    /// The text's offsets, worked out once and read as often as it has words.
    pub fn of(text: &'t str) -> Offsets<'t> {
        let mut starts: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
        starts.push(text.len());
        Offsets { text, starts }
    }

    /// The text from one offset up to another. `None` unless they are two
    /// offsets of the text, the first no greater than the second.
    pub fn between(&self, start: u64, end: u64) -> Option<&'t str> {
        let index = |offset: u64| self.starts.get(usize::try_from(offset).ok()?).copied();
        self.text.get(index(start)?..index(end)?)
    }
}
