//! The Typst compiler itself: the `typst` found on the path, which is where
//! the Worker's image puts it.
//!
//! `src/tests.rs` holds how a compiler is called. These hold what the call is
//! for, which only the compiler can show: a PDF comes back, the pinned
//! creation time is the PDF's, one source is the same bytes every time, a
//! source it refuses comes back with diagnostics that name the place, and a
//! source's name, as the Worker writes one into Typst, is read as itself.
//!
//! Nothing here installs the compiler or stands in for it, and no test is
//! skipped without it. `scripts/test-rust.sh` runs these with the one
//! `worker/Dockerfile` copies into the Worker's image.

use std::path::Path;
use xynolog::protocol_data::{WorkerCitationCasesFormat, worker_citation_cases};
use xynolog::text_offsets::Offsets;
use xynolog_worker_typst::{
    Landed, LandedCompile, PINNED_CREATION_TIMESTAMP, Refused, TypstCompiler, read_escapes,
};

const DOCUMENT: &str = "= The Analytical Engine\n\nIt was never built, and caf\u{e9}s were.\n";

/// The compiler on the path, by its whole path.
fn on_path() -> TypstCompiler {
    let path = std::env::var_os("PATH").expect("the tests have a path");
    TypstCompiler::running(
        std::env::split_paths(&path)
            .map(|directory| directory.join("typst"))
            .find(|program| program.is_file())
            .expect("the `typst` program is on the path"),
    )
}

async fn compile(source: &str) -> Result<Vec<u8>, Refused> {
    on_path()
        .compile(source)
        .await
        .expect("the compiler on the path is run")
}

async fn compiled(source: &str) -> Vec<u8> {
    compile(source).await.expect("the source compiles")
}

#[tokio::test]
async fn a_document_compiles_to_a_pdf() {
    assert!(compiled(DOCUMENT).await.starts_with(b"%PDF-"));
}

#[tokio::test]
async fn the_pinned_creation_time_is_the_pdf_s() {
    // A PDF states when it was made as `D:` and the instant's digits.
    let pinned = jiff::Timestamp::from_second(PINNED_CREATION_TIMESTAMP)
        .expect("the pinned time is an instant")
        .strftime("D:%Y%m%d%H%M%S")
        .to_string();
    let pdf = compiled(DOCUMENT).await;
    let stated: Vec<&[u8]> = pdf
        .windows(pinned.len())
        .filter(|window| {
            window
                .strip_prefix(b"D:")
                .is_some_and(|digits| digits.iter().all(u8::is_ascii_digit))
        })
        .collect();
    assert!(!stated.is_empty(), "the PDF states no time");
    for time in stated {
        assert_eq!(String::from_utf8_lossy(time), pinned);
    }
}

#[tokio::test]
async fn one_source_is_the_same_bytes_every_time() {
    assert!(compiled(DOCUMENT).await == compiled(DOCUMENT).await);
}

#[tokio::test]
async fn a_source_the_compiler_refuses_comes_back_with_where_it_is_wrong() {
    let Err(Refused(said)) = compile("= Title\n#let broken = [unclosed\n").await else {
        panic!("the compiler did not refuse it");
    };
    // What went wrong, and the file, the line and the column it went wrong at.
    assert!(said.contains("error: unclosed delimiter"), "{said}");
    assert!(said.contains("doc.typ:2:14"), "{said}");
}

#[tokio::test]
async fn a_source_that_names_a_package_is_refused() {
    for source in [
        "#import \"@preview/example:0.1.0\": *\n",
        // A package's name can be put together, so no reading of a source finds each.
        "#let package = \"@pre\" + \"view/example:0.1.0\"\n#import package: *\n",
    ] {
        let Err(Refused(said)) = compile(source).await else {
            panic!("the compiler did not refuse it: {source}");
        };
        // Refused at the proxy, and so by no answer of the packages' own server.
        assert!(said.contains("failed to download package"), "{said}");
        assert!(said.contains("Connection refused"), "{said}");
    }
}

#[tokio::test]
async fn a_file_outside_the_source_s_directory_is_refused() {
    let Err(Refused(said)) = compile("#read(\"/etc/passwd\")").await else {
        panic!("the compiler read it");
    };
    assert!(said.contains("file not found"), "{said}");
}

// ── where each cited span landed, as the compiler says ─────────────────

/// A page of a known height, so that where a mark landed can be held to it,
/// and then `text`.
fn page(text: &str) -> String {
    format!("#set page(width: 300pt, height: 200pt)\n#set text(size: 10pt)\n{text}")
}

async fn landed(source: &str, ends: &[usize]) -> Vec<Option<Landed>> {
    let LandedCompile { pdf, landed } = on_path()
        .compile_landing(source, ends)
        .await
        .expect("the compiler on the path is run")
        .expect("the marked source compiles");
    assert!(pdf.starts_with(b"%PDF-"));
    landed
}

/// The points where every mark landed, each of which must have one.
async fn points<const MARKS: usize>(source: &str, ends: [usize; MARKS]) -> [Landed; MARKS] {
    landed(source, &ends)
        .await
        .into_iter()
        .map(|point| point.expect("the mark has a point"))
        .collect::<Vec<_>>()
        .try_into()
        .expect("one answer for each end")
}

/// The offset just after the first `after` in `source`: where a span that
/// ends with it ends.
fn at(source: &str, after: &str) -> usize {
    let start = source.find(after).expect("the source has the words");
    offset(source, start + after.len())
}

/// The offset of an index in `source`.
fn offset(source: &str, index: usize) -> usize {
    Offsets::of(source)
        .offset_at(index)
        .expect("words begin and end between characters")
}

#[tokio::test]
async fn spans_that_end_on_one_line_land_on_its_baseline_and_one_on_the_next_line_lands_lower() {
    let source = page(
        "First claim here, second claim there, and a third that runs on until the line is broken by its width alone.\n",
    );
    let ends = [
        at(&source, "here"),
        at(&source, "there"),
        at(&source, "alone"),
    ];
    let [first, second, third] = points(&source, ends).await;

    // A baseline measured from the bottom of the page: on it, inside it.
    assert_eq!((first.page, second.page, third.page), (1, 1, 1));
    assert!(0.0 < first.y && first.y < 200.0, "{first:?}");
    assert!(0.0 < first.x && first.x < 300.0, "{first:?}");
    // Two ends on one line share its baseline, and the later is further along it.
    assert_eq!(first.y, second.y);
    assert!(first.x < second.x, "{first:?} {second:?}");
    // The third ends on a later line, which is lower on the page: by at least a line of 10-point text.
    assert!(third.y <= first.y - 10.0, "{first:?} {third:?}");
}

#[tokio::test]
async fn the_same_words_on_two_pages_land_on_two_pages() {
    let words = "Radiant Matter";
    let source = page(
        "On Radiant Matter, a first time.\n\n#pagebreak()\n\nOn Radiant Matter, a second time.\n",
    );
    let last = source.rfind(words).expect("the source has the words") + words.len();
    let [first, second] = points(&source, [at(&source, words), offset(&source, last)]).await;

    assert_eq!((first.page, second.page), (1, 2));
}

#[tokio::test]
async fn a_mark_before_a_full_stop_a_bracket_or_a_parenthesis_or_inside_emphasis_is_compiled_and_lands()
 {
    // A mark is code in the middle of the model's prose: what follows it must not be read as more of it.
    let source = page("It was cited(twice), [seen[x]], *bold* and done. The end");
    let ends = [
        at(&source, "cited"),
        at(&source, "seen"),
        at(&source, "*bold"),
        at(&source, "done"),
        Offsets::of(&source).len(),
    ];

    points(&source, ends).await;
}

#[tokio::test]
async fn two_citations_that_end_at_one_place_land_at_one_point() {
    let source = page("Tea is hot, they said.");
    let [first, second] = points(&source, [at(&source, "hot"), at(&source, "hot")]).await;

    assert_eq!(first, second);
}

#[tokio::test]
async fn a_mark_on_a_page_whose_height_is_auto_has_no_landing() {
    let source = "#set page(height: auto)\nTea is hot.";

    assert_eq!(landed(source, &[at(source, "hot")]).await, [None]);
}

// ── a source's name, as a PDF's source has it ──────────────────────────

/// The 32 ASCII punctuation characters as a source's name, and that name as
/// Protocol's citation table has it written in a PDF's source.
fn punctuation() -> (String, String) {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let table = worker_citation_cases(&protocol).expect("the citation table is read as its type");
    let all: String = (0..=0x7f_u8)
        .filter(u8::is_ascii_punctuation)
        .map(char::from)
        .collect();
    let written: Vec<String> = table
        .cases
        .into_iter()
        .filter(|case| {
            case.format == WorkerCitationCasesFormat::ApplicationPdf
                && case.context_names.values().eq([&all])
        })
        .map(|case| case.resolved.text)
        .collect();
    let [written] = &written[..] else {
        panic!(
            "the citation table writes the punctuation in a PDF's source {} times, where this reads it once",
            written.len()
        );
    };
    (all, written.clone())
}

#[tokio::test]
async fn a_name_written_for_a_pdf_is_read_as_itself_and_a_mark_after_it_lands() {
    // A name put in a PDF's source has each of its ASCII punctuation characters after a backslash. Each of the 32 must be read
    // by the compiler as itself, and none of them, nor what follows them, as markup.
    let (name, written) = punctuation();
    let quoted = serde_json::to_string(&name).expect("a name is written as a string");
    let read_back = format!(
        "#let name = [{written}]\n\
         #let read = if name.has(\"children\") {{ name.children.map(part => part.text).join() }} else {{ name.text }}\n\
         #assert.eq(read, {quoted})\n\
         #name\n"
    );
    assert!(compiled(&read_back).await.starts_with(b"%PDF-"));
    // What the compiler read is what the Worker looks for in the PDF's text.
    assert_eq!(read_escapes(&written), name);
    // A mark at the name's end is code just after its last escape: it lands as at any other word.
    let source = page(&format!("See {written}. Then more."));
    points(&source, [at(&source, &written)]).await;
}
