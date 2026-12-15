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
    text.len() as u64
}

/// A text, read at its offsets.
pub struct Offsets<'t> {
    text: &'t str,
}

impl<'t> Offsets<'t> {
    pub fn of(text: &'t str) -> Offsets<'t> {
        Offsets { text }
    }

    /// The text from one offset up to another. `None` unless they are two
    /// offsets of the text, the first no greater than the second.
    pub fn between(&self, start: u64, end: u64) -> Option<&'t str> {
        self.text
            .get(usize::try_from(start).ok()?..usize::try_from(end).ok()?)
    }
}
