//! Typst source compiled to a PDF by the `typst` program. For a PDF the
//! model writes Typst source, and not Markdown converted to it, and this
//! crate turns the source into the PDF's bytes.
//!
//! **How it is asked.** `typst compile --creation-timestamp 1700000000
//! doc.typ doc.pdf`, on the source written as it was given to a directory
//! made for the one compile, and removed however the compile ends.
//!
//! **A source the compiler refuses** is an answer and no failure:
//! [`Refused`], with what the compiler said. Typst's diagnostics name the
//! line and the column and point at the fault, and they are what the model
//! is handed to repair its source by.
//!
//! **What fails.** A compiler that can't be run, and one that exits well and
//! leaves no PDF or prints anything other than what it was asked, is
//! [`CompilerFailed`]: the source is not at fault, and no repair of it would
//! help. A caller who stops waiting for a compile ends the program making it.
//!
//! **Where a cited claim ended.** A PDF that cites is compiled with the end
//! of each claim marked, and the compiler is then asked where each mark
//! landed: `typst eval 'query(<xynolog-citation>).map(it => it.value)' --in
//! doc.typ --format json --creation-timestamp 1700000000`. The worker wrote
//! the claim, so the compiler can say where it is, and nothing need search
//! the PDF's text for it. The asking is of the file that was compiled, with
//! the same time, so the PDF and the points are of one layout: a mark nudges
//! the letters beside it by a fraction of a point, and a point from any other
//! compile would be off.

#![forbid(unsafe_code)]

use std::fmt;
use std::path::PathBuf;

/// The program, as it is named on the path and in what fails.
const PROGRAM: &str = "typst";

/// The creation time every compile states, in seconds since the start of
/// 1970.
///
/// Left to the clock, two compiles of one source differ in their bytes. The
/// content's checksum then moves, and the document is embedded again though
/// nothing in it changed. Which instant this is does not matter. That it is
/// always the same one does.
pub const PINNED_CREATION_TIMESTAMP: i64 = 1_700_000_000;

/// A source the compiler refused, by what the compiler said: its standard
/// error as it said it, or where it said nothing there, the status it exited
/// with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

/// The compiler failed, and not the source: this says how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerFailed(pub String);

impl fmt::Display for CompilerFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CompilerFailed {}

/// Where the compiler says a cited claim ended: on which page, and the point
/// on the baseline just after its last character.
///
/// In PDF points, measured as the PDF's text is: from the bottom left corner
/// of the page, `y` growing upward.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Landed {
    /// The page, the first being 1.
    pub page: u64,
    pub x: f64,
    pub y: f64,
}

/// A marked source that compiled.
#[derive(Debug, Clone, PartialEq)]
pub struct LandedCompile {
    pub pdf: Vec<u8>,
    /// One for each end marked, in the order they were given. `None` where
    /// the compiler gave no point a page's text is measured by.
    pub landed: Vec<Option<Landed>>,
}

/// Compiles with the `typst` program. See the crate's documentation.
pub struct TypstCompiler {
    program: PathBuf,
}

impl TypstCompiler {
    /// A compiler that runs the `typst` program found on the path.
    pub fn on_path() -> TypstCompiler {
        TypstCompiler::running(PathBuf::from(PROGRAM))
    }

    /// A compiler that runs the program at `program` in the place of the one
    /// on the path.
    pub fn running(program: PathBuf) -> TypstCompiler {
        TypstCompiler { program }
    }

    /// The PDF `source` compiles to, or what the compiler said of a source
    /// it refused.
    pub async fn compile(&self, source: &str) -> Result<Result<Vec<u8>, Refused>, CompilerFailed> {
        todo!("{} compiles {source}", self.program.display())
    }

    /// The PDF `source` compiles to with each of `ends` marked, and where
    /// each mark landed; or what the compiler said, where it refused the
    /// marked source or the asking. An end counts code points, as an offset
    /// does.
    pub async fn compile_landing(
        &self,
        source: &str,
        ends: &[usize],
    ) -> Result<Result<LandedCompile, Refused>, CompilerFailed> {
        todo!(
            "{} compiles {}",
            self.program.display(),
            mark_ends(source, ends)
        )
    }
}

/// `source` with a mark at each of `ends`, the first numbered 0.
fn mark_ends(source: &str, ends: &[usize]) -> String {
    todo!("marks {source} at {ends:?}")
}

/// Words of Typst markup with each escape of an ASCII punctuation character
/// read: the backslash dropped, and the character kept.
pub fn read_escapes(source: &str) -> String {
    todo!("reads {source}")
}

#[cfg(test)]
mod tests;
