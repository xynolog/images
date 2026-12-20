//! Typst source compiled to a PDF by the `typst` program. For a PDF the
//! model writes Typst source, and not Markdown converted to it, and this
//! crate turns the source into the PDF's bytes.
//!
//! **How it is asked.** `typst compile --creation-timestamp <time> doc.typ
//! doc.pdf`, the time always [`PINNED_CREATION_TIMESTAMP`], on the source
//! written as it was given to a directory made for the one compile, and
//! removed however the compile ends. The compiler runs in that directory, so
//! it names the source `doc.typ` in what it says, and no path of the Worker's.
//!
//! **A source the compiler refuses** is an answer and no failure:
//! [`Refused`], with what the compiler said. Typst's diagnostics name the
//! line and the column and point at the fault, and they are what the model
//! is handed to repair its source by.
//!
//! **What a source is held to.** It is a model's, written from whatever the
//! model read, and Typst is a language with loops. So each run of the
//! compiler has [`COMPILE_TIMEOUT`], after which it is ended and the source
//! is as one refused. And a source reaches nothing but itself: the compiler
//! reads no file outside the source's directory, is told nothing of the
//! Worker's environment, and is given a proxy that refuses every fetch of a
//! package.
//!
//! **What fails.** A compiler that can't be run, and one that exits well and
//! leaves no PDF or prints anything other than what it was asked, is
//! [`CompilerFailed`]: the source is not at fault, and no repair of it would
//! help. A caller who stops waiting for a compile ends the program making it.
//!
//! **Where a cited claim ended.** A PDF that cites is compiled with the end
//! of each claim marked, and the compiler is then asked where each mark
//! landed: `typst eval 'query(<xynolog-citation>).map(it => it.value)' --in
//! doc.typ --format json --creation-timestamp <time>`. The Worker wrote the
//! claim, so the compiler can say where it is, and nothing need search the
//! PDF's text for it. The asking is of the file that was compiled, with the
//! same time, so the PDF and the points are of one layout: a mark nudges the
//! letters beside it by a fraction of a point, and a point from any other
//! compile would be off.

#![forbid(unsafe_code)]

use serde::Deserialize;
use std::ffi::OsStr;
use std::fmt;
use std::fs::DirBuilder;
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::process::Command;
use uuid::Uuid;
use xynolog::text_offsets::Offsets;

/// The program, as it is named in what fails.
const PROGRAM: &str = "typst";

/// The creation time every compile states, in seconds since the start of
/// 1970.
///
/// Left to the clock, two compiles of one source differ in their bytes. The
/// content's checksum then moves, and the document is embedded again though
/// nothing in it changed. Which instant this is does not matter. That it is
/// always the same one does.
pub const PINNED_CREATION_TIMESTAMP: i64 = 1_700_000_000;

/// How long one run of the compiler may take before it is ended.
///
/// A source of 64000 tokens of prose compiles in under a fifth of a second,
/// so one that reaches this is at fault, and is not only long.
pub const COMPILE_TIMEOUT: Duration = Duration::from_secs(30);

/// What is said of a source whose compile was ended, in the place of what
/// the compiler says of one it refuses.
const TIMED_OUT: &str = "error: the source was still compiling after {seconds} seconds and was stopped. Look for a loop that runs too long";

/// The proxy the compiler is told to fetch packages through. No program can
/// listen there, so every fetch is refused at once. The compiler fetches a
/// package a source names from packages.typst.org, and has no option not to.
const CLOSED_PROXY: &str = "http://127.0.0.1:0";

/// The label every mark carries, and the one the compiler is asked about.
const LABEL: &str = "xynolog-citation";

/// How many characters of what the compiler printed a failure quotes.
const QUOTED: usize = 400;

/// A source the compiler refused, by what the compiler said: its standard
/// error as it said it, or where it said nothing there, the status it exited
/// with. Of a source still compiling after [`COMPILE_TIMEOUT`], it says so.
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
    /// A compiler that runs the `typst` program at `program`, its whole
    /// path: it is told nothing of the environment, and so of no path that a
    /// name would be looked for on.
    pub fn running(program: PathBuf) -> TypstCompiler {
        TypstCompiler { program }
    }

    /// The PDF `source` compiles to, or what the compiler said of a source
    /// it refused.
    pub async fn compile(&self, source: &str) -> Result<Result<Vec<u8>, Refused>, CompilerFailed> {
        let directory = Directory::holding(source.to_owned()).await?;
        if let Err(refused) = self.compile_in(&directory).await? {
            return Ok(Err(refused));
        }
        Ok(Ok(directory.compiled().await?))
    }

    /// The PDF `source` compiles to with each of `ends` marked, and where
    /// each mark landed; or what the compiler said, where it refused the
    /// marked source or the asking. An end is an offset of `source`, and so
    /// counts code points. One that is no offset of it panics.
    pub async fn compile_landing(
        &self,
        source: &str,
        ends: &[usize],
    ) -> Result<Result<LandedCompile, Refused>, CompilerFailed> {
        let directory = Directory::holding(mark_ends(source, ends)).await?;
        if let Err(refused) = self.compile_in(&directory).await? {
            return Ok(Err(refused));
        }
        let asked = self
            .run(
                &directory,
                &[
                    "eval".as_ref(),
                    format!("query(<{LABEL}>).map(it => it.value)").as_ref(),
                    "--in".as_ref(),
                    directory.source().as_ref(),
                    "--format".as_ref(),
                    "json".as_ref(),
                    "--creation-timestamp".as_ref(),
                    PINNED_CREATION_TIMESTAMP.to_string().as_ref(),
                ],
            )
            .await?;
        let points = match asked {
            Ok(printed) => points(&printed)?,
            Err(refused) => return Ok(Err(refused)),
        };
        let landed = (0..ends.len())
            .map(|citation| {
                // The compiler names a mark once for each time it laid it out, and the last is the one kept.
                points
                    .iter()
                    .rfind(|point| point.citation == citation)
                    .and_then(Point::turned_over)
            })
            .collect();
        Ok(Ok(LandedCompile {
            pdf: directory.compiled().await?,
            landed,
        }))
    }

    /// Compiles the source in `directory`, where the compiler leaves its PDF.
    async fn compile_in(
        &self,
        directory: &Directory,
    ) -> Result<Result<(), Refused>, CompilerFailed> {
        let ran = self
            .run(
                directory,
                &[
                    "compile".as_ref(),
                    "--creation-timestamp".as_ref(),
                    PINNED_CREATION_TIMESTAMP.to_string().as_ref(),
                    directory.source().as_ref(),
                    directory.pdf().as_ref(),
                ],
            )
            .await?;
        Ok(ran.map(drop))
    }

    /// What the program prints on its standard output, run in `directory` with
    /// `asked`, or what it said where it exited with a failure. The program is
    /// ended if the caller stops waiting for it, and after [`COMPILE_TIMEOUT`].
    async fn run(
        &self,
        directory: &Directory,
        asked: &[&OsStr],
    ) -> Result<Result<Vec<u8>, Refused>, CompilerFailed> {
        let ran = Command::new(&self.program)
            .args(asked)
            .current_dir(&directory.0)
            // A variable of the Worker's could widen what a source reaches: `TYPST_ROOT` is where the compiler may read files
            // from, which is otherwise the source's own directory, and `TYPST_FONT_PATHS` changes the PDF.
            .env_clear()
            .env("HTTPS_PROXY", CLOSED_PROXY)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let Ok(ran) = tokio::time::timeout(COMPILE_TIMEOUT, ran).await else {
            return Ok(Err(Refused(
                TIMED_OUT.replace("{seconds}", &COMPILE_TIMEOUT.as_secs().to_string()),
            )));
        };
        let output = ran.map_err(|error| match error.kind() {
            ErrorKind::NotFound => CompilerFailed(format!(
                "the `{PROGRAM}` program is not installed: {} was not found",
                self.program.display()
            )),
            _ => CompilerFailed(format!("the `{PROGRAM}` program was not run: {error}")),
        })?;
        if output.status.success() {
            return Ok(Ok(output.stdout));
        }
        Ok(Err(Refused(if output.stderr.is_empty() {
            format!(
                "{PROGRAM} exited with status {} and said nothing",
                number_of(output.status)
            )
        } else {
            String::from_utf8_lossy(&output.stderr).into_owned()
        })))
    }
}

/// The status a program exited with; of one that a signal ended, the signal's
/// number, negated.
fn number_of(status: ExitStatus) -> i32 {
    status.code().unwrap_or_else(|| {
        -status
            .signal()
            .expect("a program that exited with no status was ended by a signal")
    })
}

/// A directory made for one compile, with its source in it. It is removed
/// when this is dropped, and so however the compile ends.
struct Directory(PathBuf);

impl Directory {
    /// A new directory that holds `source`, its bytes as they are given.
    async fn holding(source: String) -> Result<Directory, CompilerFailed> {
        let within = std::env::temp_dir();
        let path = within.join(format!("{PROGRAM}-{}", Uuid::new_v4()));
        // Made and written in one piece of work off the task's thread. A caller who stops waiting for it leaves the directory
        // to be dropped with the work's answer.
        tokio::task::spawn_blocking(move || {
            DirBuilder::new().mode(0o700).create(&path)?;
            let directory = Directory(path);
            std::fs::write(directory.source(), source)?;
            Ok(directory)
        })
        .await
        .expect("writing a source does not panic")
        .map_err(|error: std::io::Error| {
            CompilerFailed(format!(
                "the source was not written to a directory of its own in {}: {error}",
                within.display()
            ))
        })
    }

    /// Where the source is.
    fn source(&self) -> PathBuf {
        self.0.join("doc.typ")
    }

    /// Where the compiler is to leave the PDF.
    fn pdf(&self) -> PathBuf {
        self.0.join("doc.pdf")
    }

    /// The PDF a compile that exited well left here.
    async fn compiled(&self) -> Result<Vec<u8>, CompilerFailed> {
        let path = self.pdf();
        tokio::fs::read(&path).await.map_err(|error| {
            CompilerFailed(format!(
                "`{PROGRAM} compile` exited well, and the PDF it was to leave at {} does not read: {error}",
                path.display()
            ))
        })
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The mark of the end numbered `citation`: a point the compiler records
/// where it lays it out, and draws nothing of.
///
/// The point is read in context, where the compiler knows it. The page's
/// height is read with it, since the compiler measures from the top of the
/// page and a PDF's text from the bottom. The `;` closes the mark, so that
/// what follows it in the model's prose is never read as more of it.
fn mark(citation: usize) -> String {
    format!(
        "#context [#metadata((citation: {citation}, page: here().position().page, \
         x: here().position().x.pt(), y: here().position().y.pt(), \
         height: if type(page.height) == length {{ page.height.pt() }} else {{ none }}))<{LABEL}>];"
    )
}

/// `source` with a mark at each of `ends`, the first of them numbered 0.
/// Marks at one end stand in the order of their numbers.
fn mark_ends(source: &str, ends: &[usize]) -> String {
    let offsets = Offsets::of(source);
    let between = |start, end| {
        offsets
            .between(start, end)
            .expect("the end of a claim is an offset of its source")
    };
    let mut numbered: Vec<(usize, usize)> = ends
        .iter()
        .enumerate()
        .map(|(citation, end)| (*end, citation))
        .collect();
    numbered.sort_unstable();
    let mut marked = String::new();
    let mut from = 0;
    for (end, citation) in numbered {
        marked.push_str(between(from, end));
        marked.push_str(&mark(citation));
        from = end;
    }
    marked.push_str(between(from, offsets.len()));
    marked
}

/// A mark's point, as the compiler reports it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    citation: usize,
    page: u64,
    x: f64,
    y: f64,
    /// The page's height, or `None` where it is `auto`, which is no length.
    /// It is always stated.
    #[serde(deserialize_with = "Option::deserialize")]
    height: Option<f64>,
}

impl Point {
    /// The point measured from the bottom of its page, where the compiler
    /// measured it from the top: `None` where it has no page height to turn
    /// it by.
    fn turned_over(&self) -> Option<Landed> {
        self.height.map(|height| Landed {
            page: self.page,
            x: self.x,
            y: height - self.y,
        })
    }
}

/// The marks' points, from what the compiler printed of them.
fn points(printed: &[u8]) -> Result<Vec<Point>, CompilerFailed> {
    serde_json::from_slice(printed).map_err(|error| {
        let quoted: String = String::from_utf8_lossy(printed)
            .chars()
            .take(QUOTED)
            .collect();
        CompilerFailed(format!(
            "`{PROGRAM} eval` printed what is no list of the marks' points ({error}): {quoted:?}"
        ))
    })
}

/// Words of Typst markup with each escape of an ASCII punctuation character
/// read: the backslash dropped, and the character kept.
///
/// These are the escapes the Worker writes in a name it puts in a PDF's
/// source, and the ones a model writes most. Typst's other escapes, a code
/// point written `\u{…}` and a backslash before white space, which breaks the
/// line, the Worker never writes, and they are left as they are.
pub fn read_escapes(source: &str) -> String {
    let mut read = String::with_capacity(source.len());
    let mut characters = source.chars().peekable();
    while let Some(character) = characters.next() {
        let escaped = match character {
            '\\' => characters.next_if(char::is_ascii_punctuation),
            _ => None,
        };
        read.push(escaped.unwrap_or(character));
    }
    read
}

#[cfg(test)]
mod python_census;
#[cfg(test)]
mod tests;
