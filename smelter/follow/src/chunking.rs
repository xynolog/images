//! Where a text is cut into the chunks that are embedded, each a point of the
//! index.
//!
//! Every length and every position here counts Unicode code points, as a
//! text offset does: a piece's size, the overlap, where a cut is made and
//! where the next one starts. A string's own index is met only through the
//! SDK's `Offsets`. Protocol's `specs/src/text/chunk-cases.json` holds the
//! rule, and `tests/chunk_cases.rs` holds this to it.
//!
//! How a text is cut decides what the index holds, and is the Smelter's own
//! choice. The Worker cuts a text for a model by the same rule, and each of
//! the two is held to the table.

use std::fmt;

use xynolog::text_offsets::Offsets;

/// About four code points to a token, for English text.
const CODE_POINTS_PER_TOKEN: usize = 4;

/// Where a cut may be moved back to, in the order they are tried: what marks
/// the break, and how much of the mark the piece keeps. A blank line, and the
/// cut is where it starts. The end of a sentence, a full stop and a space,
/// and the cut is after the full stop. A space (U+0020 and no other), and the
/// cut is where it is. Each mark is ASCII, so its length in code points is
/// its length in bytes.
const BREAKS: [(&str, usize); 3] = [("\n\n", 0), (". ", 1), (" ", 0)];

/// How a text is cut: the size of a piece and what each cut keeps of the
/// piece before, both in tokens. Its chunk size is at least 1, which `new`
/// holds it to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunking {
    chunk_size: u64,
    overlap: u64,
}

/// A chunk size of 0, refused when the chunking is made: its window is
/// empty, so a cut takes nothing and names the offset it began at as the
/// next, and a text cut whole with it is never done. An overlap under 0, the
/// table's other refusal, is no `u64`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkingRefused;

impl fmt::Display for ChunkingRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a chunk size of 0 tokens cannot cut a text: it must be at least 1")
    }
}

impl std::error::Error for ChunkingRefused {}

impl Chunking {
    pub fn new(chunk_size: u64, overlap: u64) -> Result<Chunking, ChunkingRefused> {
        if chunk_size == 0 {
            return Err(ChunkingRefused);
        }
        Ok(Chunking {
            chunk_size,
            overlap,
        })
    }

    /// A number of tokens, in code points. One beyond what an offset can be
    /// is beyond the end of every text, and is held at the most an offset
    /// can be.
    fn code_points(tokens: u64) -> usize {
        usize::try_from(tokens)
            .unwrap_or(usize::MAX)
            .saturating_mul(CODE_POINTS_PER_TOKEN)
    }

    fn window(&self) -> usize {
        Chunking::code_points(self.chunk_size)
    }

    fn overlap(&self) -> usize {
        Chunking::code_points(self.overlap)
    }
}

/// One piece of a text, and the offset the next cut starts at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    pub piece: String,
    pub next: usize,
}

/// An offset `at` that a text of `length` code points does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoOffset {
    pub at: usize,
    pub length: usize,
}

impl fmt::Display for NoOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "offset {} is not in a text of {} code points",
            self.at, self.length
        )
    }
}

impl std::error::Error for NoOffset {}

/// About how many tokens `text` is: its length in code points, divided by
/// four and rounded up. It is the one estimate here: a piece is sized by it.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(CODE_POINTS_PER_TOKEN)
}

/// One piece, cut from the offset `at`, and where the next one starts.
///
/// The piece's window ends `chunk_size` tokens on, or where the text does.
/// Short of the end of the text the cut is moved back to a break, the first
/// of `BREAKS` that has one after the window's middle. The piece is the text
/// from `at` to the cut, without the white space at its two ends: what
/// Unicode gives the White_Space property, which is `char::is_whitespace`.
/// The next cut starts an overlap before this one ended, or where this one
/// ended when that would be no further on than `at`; a cut that reaches the
/// end of the text answers the text's length, and one made there takes
/// nothing and answers it again.
pub fn cut_chunk(text: &str, at: usize, chunking: &Chunking) -> Result<Cut, NoOffset> {
    cut_in(&Offsets::of(text), at, chunking)
}

fn cut_in(offsets: &Offsets<'_>, at: usize, chunking: &Chunking) -> Result<Cut, NoOffset> {
    let length = offsets.len();
    let between = |start, end| {
        offsets
            .between(start, end)
            .expect("a cut is between two offsets of its text")
    };
    if at > length {
        return Err(NoOffset { at, length });
    }
    let window = chunking.window();
    let middle = at.saturating_add(window / 2);
    let mut end = at.saturating_add(window).min(length);

    if end < length {
        for (mark, kept) in BREAKS {
            // Where the mark last starts at or before the window's end. One that starts there counts.
            let searched = between(0, (end + mark.len()).min(length));
            let found = searched.rfind(mark).map(|index| {
                offsets
                    .offset_at(index)
                    .expect("a mark found in a text starts at one of its characters")
            });
            if let Some(found) = found.filter(|found| *found > middle) {
                end = found + kept;
                break;
            }
        }
    }

    let piece = between(at, end).trim().to_owned();
    // Reaching the end ends the walk. An overlap taken here would hand out one more cut of nothing but
    // text this piece already holds: a point of the index that says nothing the one before it does not.
    if end >= length {
        return Ok(Cut {
            piece,
            next: length,
        });
    }
    let back = end.saturating_sub(chunking.overlap());
    Ok(Cut {
        piece,
        next: if back > at { back } else { end },
    })
}

/// `text` cut whole: none for the empty text, the text itself when it is one
/// piece's size or less, otherwise each cut's piece. The cuts are made from
/// 0, each at the `next` of the one before, until one reaches the end of the
/// text. A piece that is empty is left out.
pub fn chunk_text(text: &str, chunking: &Chunking) -> Vec<String> {
    let offsets = Offsets::of(text);
    let length = offsets.len();
    if length == 0 {
        return Vec::new();
    }
    if u64::try_from(estimate_tokens(text)).is_ok_and(|tokens| tokens <= chunking.chunk_size) {
        return vec![text.to_owned()];
    }
    let mut pieces = Vec::new();
    let mut at = 0;
    while at < length {
        let cut =
            cut_in(&offsets, at, chunking).expect("each cut of a walk starts within its text");
        if !cut.piece.is_empty() {
            pieces.push(cut.piece);
        }
        at = cut.next;
    }
    pieces
}
