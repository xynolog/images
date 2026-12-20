//! How the compiler is run, held with a program of this file's own in the
//! place of the one on the path: a shell script that keeps what it was run
//! with and does as its test says. So these hold the crate's side of the
//! call: the arguments and their order, the creation time every compile
//! pins, the source as the compiler finds it, the bytes answered, what is
//! answered of a refusal, and that nothing is left behind.
//! `tests/compiler.rs` runs the compiler itself. How a claim's words are read
//! as the compiler renders them needs no compiler, and is held here too.
//!
//! A script is written and then run. A process another test starts while one
//! test's script is still open for writing would hold it open, and the
//! script would then not run, so each test here that runs one holds
//! `STANDING_IN` for as long. Holding it, a test also sees no other test's
//! compile among the directories compiles make.

use super::*;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::{Mutex, MutexGuard};

static STANDING_IN: Mutex<()> = Mutex::const_new(());

const SOURCE: &str = "= Caf\u{e9} \u{1f600}\r\n\r\nBody text.\n";

/// The directories of compiles that there are.
fn compiles() -> BTreeSet<PathBuf> {
    std::fs::read_dir(std::env::temp_dir())
        .expect("the directory for temporary files is read")
        .map(|entry| entry.expect("its entry is read").path())
        .filter(|path| name_of(path).starts_with("typst-"))
        .collect()
}

fn name_of(path: &Path) -> &str {
    path.file_name()
        .and_then(OsStr::to_str)
        .expect("a file's name is text")
}

/// A directory of a test's own, removed when it is dropped, with this test
/// holding `STANDING_IN` for as long.
struct StandIn {
    directory: PathBuf,
    /// The directories of compiles there were before the test made any.
    before: BTreeSet<PathBuf>,
    _alone: MutexGuard<'static, ()>,
}

impl StandIn {
    async fn new(test: &str) -> StandIn {
        let alone = STANDING_IN.lock().await;
        let directory = std::env::temp_dir().join(format!(
            "xynolog-worker-typst-{}-{test}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("the test's directory is made");
        StandIn {
            directory,
            before: compiles(),
            _alone: alone,
        }
    }

    /// A compiler that keeps its arguments, one to a line, and the source it
    /// was pointed at, and then runs `body`, a shell script. `$kept` is where
    /// it keeps them.
    fn does(&self, body: &str) -> TypstCompiler {
        let program = self.directory.join(PROGRAM);
        let script = format!(
            "#!/bin/sh\nkept='{}'\nprintf '%s\\n' \"$@\" > \"$kept/argv\"\ncat \"$4\" > \"$kept/source\"\n{body}\n",
            self.directory.display()
        );
        std::fs::write(&program, script).expect("the script is written");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("the script is made a program");
        TypstCompiler::running(program)
    }

    /// A compiler that compiles to a stand-in PDF, keeping the marked source,
    /// and answers where the marks landed with `answered`.
    fn landing(&self, answered: &str) -> TypstCompiler {
        self.does(&format!(
            "case \"$1\" in\n\
             compile) cp \"$4\" \"$kept/marked\"; printf '%%PDF-MARKED' > \"$5\";;\n\
             eval) printf '%s\\n' \"$@\" > \"$kept/eval-argv\"; printf '%s' '{answered}';;\n\
             esac"
        ))
    }

    /// What the stand-in kept as `name`.
    fn kept(&self, name: &str) -> String {
        std::fs::read_to_string(self.directory.join(name)).expect("the stand-in kept it")
    }

    /// Holds that no compile's directory is left of those the test made.
    fn left_nothing(&self) {
        assert_eq!(compiles(), self.before);
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn refused<T>(said: &str) -> Result<Result<T, Refused>, CompilerFailed> {
    Ok(Err(Refused(said.to_owned())))
}

fn failure<T>(result: Result<T, CompilerFailed>) -> String {
    match result {
        Ok(_) => panic!("the compiler did not fail"),
        Err(CompilerFailed(why)) => why,
    }
}

#[tokio::test]
async fn a_source_is_compiled_with_the_creation_time_pinned_and_the_compiler_s_bytes_are_answered()
{
    let stand_in = StandIn::new("compiled").await;
    // The bytes are no text: a PDF is not.
    let typst = stand_in.does(r#"printf '%%PDF-STAND-IN\000\377' > "$5""#);

    assert_eq!(
        typst.compile(SOURCE).await,
        Ok(Ok(b"%PDF-STAND-IN\x00\xff".to_vec()))
    );

    let argv = stand_in.kept("argv");
    let [subcommand, option, timestamp, source, pdf] = argv.lines().collect::<Vec<_>>()[..] else {
        panic!("the compiler was run with {argv:?}");
    };
    assert_eq!(
        (subcommand, option, timestamp),
        ("compile", "--creation-timestamp", "1700000000")
    );
    // The source and the PDF are side by side, in a directory made for this one compile.
    let (source, pdf) = (Path::new(source), Path::new(pdf));
    assert_eq!((name_of(source), name_of(pdf)), ("doc.typ", "doc.pdf"));
    assert_eq!(source.parent(), pdf.parent());
    let directory = source.parent().expect("the source is in a directory");
    assert_eq!(directory.parent(), Some(std::env::temp_dir().as_path()));
    assert!(name_of(directory).starts_with("typst-"));
    // The compiler found the source as it was given, in UTF-8, its line ends untouched.
    assert_eq!(stand_in.kept("source"), SOURCE);
}

#[tokio::test]
async fn a_source_the_compiler_refuses_answers_what_the_compiler_said() {
    let stand_in = StandIn::new("refused").await;
    let said = "error: unclosed delimiter\n  \u{250c}\u{2500} doc.typ:3:9\n  \u{2502}\n3 \u{2502} #let broken = [unclosed\n  \u{2502}               ^\n\n";
    let typst = stand_in.does(&format!(
        "echo 'not the diagnostics'\nprintf '%s' '{said}' >&2\nexit 1"
    ));

    assert_eq!(
        typst.compile("#let broken = [unclosed").await,
        refused(said)
    );
}

#[tokio::test]
async fn the_compiler_runs_where_the_source_is_and_so_names_it_by_its_file_s_name_alone() {
    // It names a file by its path from where it is run. From anywhere else, what the model is handed to repair its source by
    // would say where the Worker keeps it.
    let stand_in = StandIn::new("where").await;
    let typst =
        stand_in.does("[ \"$(dirname \"$4\")\" -ef . ] && echo 'in its directory' >&2; exit 1");
    assert_eq!(typst.compile(SOURCE).await, refused("in its directory\n"));
    let typst = stand_in.does(
        "[ \"$1\" = compile ] && exec touch \"$5\"\n[ \"$(dirname \"$4\")\" -ef . ] && echo 'in its directory' >&2; exit 1",
    );
    assert_eq!(
        typst.compile_landing(SOURCE, &[]).await,
        refused("in its directory\n")
    );
}

#[tokio::test]
async fn what_the_compiler_said_is_read_as_utf_8_and_a_byte_that_is_none_is_replaced() {
    let stand_in = StandIn::new("no-utf-8").await;
    let typst = stand_in.does(r"printf 'error: \377 here\n' >&2; exit 1");

    assert_eq!(
        typst.compile(SOURCE).await,
        refused("error: \u{fffd} here\n")
    );
}

#[tokio::test]
async fn a_compiler_that_refuses_and_says_nothing_answers_the_status_it_exited_with() {
    let stand_in = StandIn::new("says-nothing").await;

    assert_eq!(
        stand_in.does("exit 3").compile(SOURCE).await,
        refused("typst exited with status 3 and said nothing")
    );
    // One that a signal ended has no status of its own: the signal's number is said, negated.
    assert_eq!(
        stand_in.does("kill -KILL $$").compile(SOURCE).await,
        refused("typst exited with status -9 and said nothing")
    );
}

#[tokio::test]
async fn what_the_compiler_says_of_a_source_it_compiles_is_no_refusal() {
    let stand_in = StandIn::new("warned").await;
    let typst = stand_in.does(
        "echo 'warning: unknown font family: no such font' >&2\nprintf '%%PDF-WARNED' > \"$5\"",
    );

    assert_eq!(typst.compile(SOURCE).await, Ok(Ok(b"%PDF-WARNED".to_vec())));
}

#[tokio::test]
async fn the_compiler_is_told_nothing_of_the_worker_s_environment_and_every_fetch_is_refused() {
    // Cargo sets variables of its own for a test, and a program that is run is told them unless it is kept from them. The
    // compiler may be told none.
    let ran = Command::new("/usr/bin/env").output().await;
    let told = String::from_utf8(ran.expect("env runs").stdout).expect("UTF-8");
    assert!(
        told.lines()
            .any(|line| line.starts_with("CARGO_MANIFEST_DIR="))
    );
    let stand_in = StandIn::new("environment").await;
    let typst = stand_in.does("env > \"$kept/env\"\nprintf '%%PDF-STAND-IN' > \"$5\"");

    typst
        .compile(SOURCE)
        .await
        .expect("the compiler runs")
        .expect("the source compiles");

    let told = stand_in.kept("env");
    let told: BTreeSet<&str> = told
        .lines()
        // What a shell sets for itself is no part of what it was told.
        .filter(|line| {
            !["PATH=", "PWD=", "OLDPWD=", "SHLVL=", "_="]
                .iter()
                .any(|own| line.starts_with(own))
        })
        .collect();
    assert_eq!(told, BTreeSet::from(["HTTPS_PROXY=http://127.0.0.1:0"]));
}

/// What a source is told to be whose compile was ended.
const ENDED: &str = "error: the source was still compiling after 30 seconds and was stopped. Look for a loop that runs too long";

// The clock is paused: it stands still while there is work to do, and goes to the next wait's end when there is none.
#[tokio::test(start_paused = true)]
async fn a_run_that_is_not_done_in_its_time_is_ended_and_its_source_is_as_one_refused() {
    let stand_in = StandIn::new("timed-out").await;
    let began = tokio::time::Instant::now();

    let compiled = stand_in.does("exec sleep 600").compile("#endless").await;
    assert_eq!(compiled, refused(ENDED));
    assert_eq!(began.elapsed().as_secs(), PDF_COMPILE_TIMEOUT.as_secs());
    stand_in.left_nothing();

    // The asking where the marks landed is a run of its own. While a thread works the paused clock stands still, so this one
    // holds it until the asking has begun: the compile before it is done in its time.
    let asking = stand_in.directory.join("asking");
    let begun = tokio::task::spawn_blocking(move || {
        while !asking.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let landed = stand_in
        .does("case \"$1\" in\ncompile) printf '%%PDF-MARKED' > \"$5\";;\neval) : > \"$kept/asking\"; exec sleep 600;;\nesac")
        .compile_landing("Tea is hot.", &[11])
        .await;
    assert_eq!(landed, refused(ENDED));
    begun.await.expect("the asking began");
    stand_in.left_nothing();
}

#[tokio::test]
async fn nothing_is_left_of_a_compile_s_directory_however_it_ended() {
    let stand_in = StandIn::new("nothing-left").await;
    for (how, body) in [
        ("compiled", "printf '%%PDF-STAND-IN' > \"$5\""),
        ("refused", "echo 'error: refused' >&2\nexit 1"),
    ] {
        let answered = stand_in.does(body).compile(SOURCE).await;
        assert_eq!(
            answered.expect("the compiler runs").is_ok(),
            how == "compiled"
        );

        // The compile was made, in a directory of its own, and that directory is gone.
        let argv = stand_in.kept("argv");
        let source = Path::new(argv.lines().nth(3).expect("the source is named"));
        let directory = source.parent().expect("the source is in a directory");
        assert_eq!(directory.parent(), Some(std::env::temp_dir().as_path()));
        assert!(
            !directory.exists(),
            "{how}: {} is left",
            directory.display()
        );
        stand_in.left_nothing();
    }
}

#[tokio::test]
async fn a_compile_nobody_waits_for_any_longer_is_ended_and_leaves_nothing() {
    let stand_in = StandIn::new("dropped").await;
    let typst = stand_in
        .does("echo $$ > \"$kept/pid.part\"\nmv \"$kept/pid.part\" \"$kept/pid\"\nexec sleep 600");
    let pid = stand_in.directory.join("pid");
    let started = async {
        while !pid.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        answered = typst.compile(SOURCE) => panic!("the compiler answered {answered:?}"),
        () = started => {}
    }

    stand_in.left_nothing();
    let pid = stand_in.kept("pid");
    let ended = async {
        while Command::new("sh")
            .args(["-c", "kill -0 \"$0\"", pid.trim()])
            .stderr(Stdio::null())
            .status()
            .await
            .expect("the shell is run")
            .success()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), ended)
        .await
        .expect("the program is ended");
}

#[tokio::test]
async fn a_machine_without_the_compiler_fails_loudly_and_blames_no_source() {
    let stand_in = StandIn::new("not-installed").await;
    let typst = TypstCompiler::running(stand_in.directory.join(PROGRAM));

    // No source is at fault where nothing compiled it: the failure is the machine's, and is not answered as a refusal to repair.
    let why = failure(typst.compile(SOURCE).await);
    assert!(why.contains("`typst` program is not installed"), "{why}");
    stand_in.left_nothing();
}

#[tokio::test]
async fn a_compiler_that_exits_well_and_leaves_no_pdf_fails_loudly() {
    let stand_in = StandIn::new("no-pdf").await;

    let why = failure(stand_in.does("exit 0").compile(SOURCE).await);
    assert!(why.contains("doc.pdf"), "{why}");
    stand_in.left_nothing();
}

// ── a compile that says where each cited span landed ───────────────────

/// The mark the first citation's end is given: a point Typst can be asked for
/// after the compile, which draws nothing.
const MARK_0: &str = "#context [#metadata((citation: 0, page: here().position().page, x: here().position().x.pt(), y: here().position().y.pt(), height: if type(page.height) == length { page.height.pt() } else { none }))<xynolog-citation>];";

/// The mark the second citation's end is given.
fn mark_1() -> String {
    MARK_0.replace("citation: 0", "citation: 1")
}

#[test]
fn each_end_is_marked_where_it_is_and_the_marks_are_numbered_in_the_order_given() {
    let text = "Paris is old. Rome is older.";
    assert_eq!(
        mark_ends(text, &[13, 28]),
        format!("Paris is old.{MARK_0} Rome is older.{}", mark_1())
    );
    // The number is the citation's, wherever its end stands.
    assert_eq!(
        mark_ends(text, &[28, 13]),
        format!("Paris is old.{} Rome is older.{MARK_0}", mark_1())
    );
}

#[test]
fn two_citations_that_end_at_one_place_are_two_marks_there() {
    assert_eq!(
        mark_ends("Tea is hot.", &[11, 11]),
        format!("Tea is hot.{MARK_0}{}", mark_1())
    );
}

#[test]
fn an_end_counts_code_points() {
    // A character outside the Basic Multilingual Plane before the end is one code point.
    assert_eq!(
        mark_ends("\u{1f600} ok.", &[5]),
        format!("\u{1f600} ok.{MARK_0}")
    );
}

/// What a landing compile answers of the stand-in's PDF.
fn landed(landed: Vec<Option<Landed>>) -> Result<Result<LandedCompile, Refused>, CompilerFailed> {
    Ok(Ok(LandedCompile {
        pdf: b"%PDF-MARKED".to_vec(),
        landed,
    }))
}

#[tokio::test]
async fn a_landing_compile_marks_the_ends_compiles_pinned_and_asks_the_same_source_where_each_mark_landed()
 {
    let stand_in = StandIn::new("landing").await;
    let typst = stand_in.landing(r#"[{"citation":0,"page":1,"x":10.5,"y":20.25,"height":200}]"#);

    // Typst measures from the top of the page and the PDF's text from the bottom: the point is turned over with the page's height.
    assert_eq!(
        typst.compile_landing("Tea is hot.", &[11]).await,
        landed(vec![Some(Landed {
            page: 1,
            x: 10.5,
            y: 179.75
        })])
    );
    assert_eq!(stand_in.kept("marked"), format!("Tea is hot.{MARK_0}"));
    let asked = stand_in.kept("eval-argv");
    let asked: Vec<&str> = asked.lines().collect();
    assert_eq!(
        asked[..3],
        [
            "eval",
            "query(<xynolog-citation>).map(it => it.value)",
            "--in"
        ]
    );
    assert_eq!(name_of(Path::new(asked[3])), "doc.typ");
    assert_eq!(
        asked[4..],
        ["--format", "json", "--creation-timestamp", "1700000000"]
    );
    stand_in.left_nothing();
}

#[tokio::test]
async fn a_mark_on_a_page_whose_height_is_auto_has_no_landing() {
    let stand_in = StandIn::new("auto").await;
    // Nothing turns a point measured from the top of such a page over: its height is not a length.
    let typst = stand_in.landing(r#"[{"citation":0,"page":1,"x":10,"y":20,"height":null}]"#);

    assert_eq!(
        typst.compile_landing("Tea is hot.", &[11]).await,
        landed(vec![None])
    );
}

#[tokio::test]
async fn a_mark_the_query_does_not_answer_has_no_landing() {
    let stand_in = StandIn::new("unanswered").await;
    let typst = stand_in.landing(r#"[{"citation":1,"page":2,"x":10,"y":20,"height":200}]"#);

    assert_eq!(
        typst.compile_landing("One. Two.", &[4, 9]).await,
        landed(vec![
            None,
            Some(Landed {
                page: 2,
                x: 10.0,
                y: 180.0
            })
        ])
    );
}

#[tokio::test]
async fn a_mark_that_landed_twice_is_where_it_last_landed() {
    let stand_in = StandIn::new("twice").await;
    // A heading the document's outline repeats is laid out twice, and the mark in it with it.
    let typst = stand_in.landing(
        r#"[{"citation":0,"page":1,"x":10,"y":20,"height":200},{"citation":0,"page":2,"x":30,"y":40,"height":200}]"#,
    );

    assert_eq!(
        typst.compile_landing("= Tea is hot.", &[13]).await,
        landed(vec![Some(Landed {
            page: 2,
            x: 30.0,
            y: 160.0
        })])
    );
}

#[tokio::test]
async fn an_answer_that_is_not_the_marks_points_fails_and_blames_no_source() {
    let stand_in = StandIn::new("no-points").await;
    for answered in [
        "",
        "not JSON",
        r#"[{"citation":0,"page":1,"x":10,"y":20}]"#,
        r#"[{"citation":0,"page":1,"x":10,"y":20,"height":200,"width":300}]"#,
        r#"[{"citation":0,"page":"1","x":10,"y":20,"height":200}]"#,
    ] {
        let why = failure(
            stand_in
                .landing(answered)
                .compile_landing("Tea is hot.", &[11])
                .await,
        );
        assert!(why.contains("`typst eval` printed"), "{answered}: {why}");
        stand_in.left_nothing();
    }
}

#[tokio::test]
async fn a_marked_source_the_compiler_refuses_answers_what_it_said() {
    let stand_in = StandIn::new("marked-badly").await;
    let typst = stand_in.does("echo 'error: marked badly' >&2\nexit 1");

    assert_eq!(
        typst.compile_landing("Tea is hot.", &[11]).await,
        refused("error: marked badly\n")
    );
}

#[tokio::test]
async fn a_query_that_fails_answers_what_the_compiler_said() {
    let stand_in = StandIn::new("query-fails").await;
    let typst = stand_in.does(
        "case \"$1\" in\n\
         compile) printf '%%PDF-MARKED' > \"$5\";;\n\
         eval) echo 'error: no such label' >&2; exit 1;;\n\
         esac",
    );

    assert_eq!(
        typst.compile_landing("Tea is hot.", &[11]).await,
        refused("error: no such label\n")
    );
}

// ── a claim's words, as the compiler renders them ──────────────────────

#[test]
fn each_escaped_ascii_punctuation_character_is_read_as_itself() {
    let punctuation = r##"!"#$%&'()*+,-./:;<=>?@[\]^_`{|}~"##;
    let escaped: String = punctuation
        .chars()
        .flat_map(|character| ['\\', character])
        .collect();
    assert_eq!(read_escapes(&escaped), punctuation);
    assert_eq!(
        read_escapes(r"Notes \(1879\) cost \$5"),
        "Notes (1879) cost $5"
    );
}

#[test]
fn an_escaped_backslash_is_read_first_and_what_follows_it_is_its_own() {
    // `\\*` is a backslash, and then an asterisk that the escape does not reach.
    assert_eq!(read_escapes(r"a\\*b"), r"a\*b");
}

#[test]
fn what_the_worker_never_writes_is_left_as_it_is() {
    // A code point written by its number, a backslash before white space or a letter, and one that ends the words.
    let left = r"\u{1F600} a\ b \x c\";
    assert_eq!(read_escapes(left), left);
    assert_eq!(read_escapes("No escape here."), "No escape here.");
}
