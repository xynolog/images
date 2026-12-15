//! How the engine reads what the program prints, what it makes of a program
//! that fails, and how it measures its stamp, held with a program of this
//! file's own in the place of the one on the path: a shell script that prints
//! what a test states.
//!
//! A script is written and then run. A process another test starts while one
//! test's script is still open for writing would hold it open, and the
//! script would then not run, so each test here holds `STANDING_IN` for as
//! long as it writes and runs its scripts.

use super::*;
use std::os::unix::fs::PermissionsExt;
use tokio::sync::{Mutex, MutexGuard};

static STANDING_IN: Mutex<()> = Mutex::const_new(());

/// The first row the program prints, with `|` where it prints a tab.
const HEADER: &str =
    "level|page_num|block_num|par_num|line_num|word_num|left|top|width|height|conf|text";

/// A directory of a test's own, removed when it is dropped, with this test
/// holding `STANDING_IN` for as long.
struct StandIn {
    directory: PathBuf,
    _alone: MutexGuard<'static, ()>,
}

impl StandIn {
    async fn new(test: &str) -> StandIn {
        let alone = STANDING_IN.lock().await;
        let directory = std::env::temp_dir().join(format!(
            "xynolog-smelter-tesseract-{}-{test}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("the test's directory is made");
        StandIn {
            directory,
            _alone: alone,
        }
    }

    /// A program named `tesseract` here that runs `script`, a shell script.
    fn program(&self, script: &str) -> PathBuf {
        let program = self.directory.join(PROGRAM);
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("the script is written");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("the script is made a program");
        program
    }

    /// An engine that runs `script`, with no stamp measured: what is held
    /// with it is how it reads images.
    fn engine(&self, script: &str) -> TesseractEngine {
        TesseractEngine {
            program: self.program(script),
            stamp: String::new(),
        }
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// A shell script that takes what it is given and prints `rows` as the
/// program prints its table. `|` stands for a tab.
fn printing(rows: &[&str]) -> String {
    let table: String = rows
        .iter()
        .map(|row| format!("{}\\n", row.replace('|', "\\t")))
        .collect();
    format!("/bin/cat > /dev/null\nprintf '{table}'")
}

/// An image of one white pixel, which no stand-in looks at.
fn image() -> Pixels {
    Pixels::new(1, 1, vec![0xFF; 3]).expect("one pixel")
}

fn failure<T>(result: Result<T, OcrFailed>) -> String {
    match result {
        Ok(_) => panic!("it did not fail"),
        Err(OcrFailed(why)) => why,
    }
}

#[tokio::test]
async fn a_program_that_is_not_installed_fails_by_its_name() {
    let stand_in = StandIn::new("not-installed").await;
    let missing = stand_in.directory.join(PROGRAM);
    let why = failure(TesseractEngine::running(missing.clone()).await);
    assert!(
        why.contains("`tesseract` program is not installed"),
        "{why}"
    );
    let engine = TesseractEngine {
        program: missing,
        stamp: String::new(),
    };
    let why = failure(engine.read(&[image()]).await);
    assert!(
        why.contains("`tesseract` program is not installed"),
        "{why}"
    );
    // No image, and no program is run.
    assert_eq!(engine.read(&[]).await, Ok(Vec::new()));
}

#[tokio::test]
async fn a_program_that_exits_with_a_failure_fails_with_what_it_said() {
    let stand_in = StandIn::new("exits").await;
    let engine = stand_in.engine("/bin/cat > /dev/null\necho 'no such language' >&2\nexit 3");
    let why = failure(engine.read(&[image()]).await);
    assert_eq!(
        why,
        "`tesseract stdin stdout --oem 1 --psm 3 -l eng tsv` exited with 3: no such language"
    );
}

#[tokio::test]
async fn a_program_that_prints_what_is_no_table_fails_by_its_name() {
    let stand_in = StandIn::new("no-table").await;
    for (what, script) in [
        ("no table", "/bin/cat > /dev/null\necho 'Hello world'".to_owned()),
        (
            "a word with no line",
            printing(&[HEADER, "5|1|1|1|1|1|10|10|80|30|96.5|Hello"]),
        ),
        (
            "a row a column short",
            printing(&[HEADER, "4|1|1|1|1|0|10|10|180|30|-1"]),
        ),
        (
            "a word where a number belongs",
            printing(&[HEADER, "4|1|1|1|1|0|ten|10|180|30|-1|"]),
        ),
        (
            "a level the program has not",
            printing(&[HEADER, "6|1|1|1|1|0|10|10|180|30|-1|"]),
        ),
        (
            "a line twice",
            printing(&[HEADER, "4|1|1|1|1|0|10|10|180|30|-1|", "4|1|1|1|1|0|10|10|180|30|-1|"]),
        ),
        (
            "a last row with no end",
            "/bin/cat > /dev/null\nprintf 'level\\tpage_num\\tblock_num\\tpar_num\\tline_num\\tword_num\\tleft\\ttop\\twidth\\theight\\tconf\\ttext'".to_owned(),
        ),
    ] {
        let why = failure(stand_in.engine(&script).read(&[image()]).await);
        assert!(
            why.contains("`tesseract` program printed what is no TSV"),
            "{what}: {why}"
        );
    }
}

#[tokio::test]
async fn a_table_is_read_as_its_paragraphs_of_lines_of_words() {
    let stand_in = StandIn::new("table").await;
    let engine = stand_in.engine(&printing(&[
        HEADER,
        "1|1|0|0|0|0|0|0|240|140|-1|",
        "2|1|1|0|0|0|10|10|180|30|-1|",
        "3|1|1|1|0|0|10|10|180|30|-1|",
        "4|1|1|1|1|0|10|10|180|30|-1|",
        "5|1|1|1|1|1|10|10|80|30|96.5|Hello",
        "5|1|1|1|1|2|100|12|90|28|91.25|world",
        "2|1|2|0|0|0|10|60|50|20|-1|",
        "3|1|2|1|0|0|10|60|50|20|-1|",
        "4|1|2|1|1|0|10|60|50|20|-1|",
        "5|1|2|1|1|1|10|60|50|20|95| ",
    ]));
    let boxed = |x0: f64, y0: f64, x1: f64, y1: f64| Rect { x0, y0, x1, y1 };
    let hello = OcrWord {
        text: "Hello".to_owned(),
        confidence: 96.5,
        rect: boxed(10.0, 10.0, 90.0, 40.0),
    };
    let world = OcrWord {
        text: "world".to_owned(),
        confidence: 91.25,
        rect: boxed(100.0, 12.0, 190.0, 40.0),
    };
    // A word of blank text is handed over: which words count is not the
    // engine's to say.
    let blank = OcrWord {
        text: " ".to_owned(),
        confidence: 95.0,
        rect: boxed(10.0, 60.0, 60.0, 80.0),
    };
    let first = OcrParagraph {
        lines: vec![OcrLine {
            rect: boxed(10.0, 10.0, 190.0, 40.0),
            words: vec![hello, world],
        }],
    };
    let second = OcrParagraph {
        lines: vec![OcrLine {
            rect: boxed(10.0, 60.0, 60.0, 80.0),
            words: vec![blank],
        }],
    };
    assert_eq!(
        engine.read(&[image()]).await,
        Ok(vec![OcrRead {
            paragraphs: vec![first, second]
        }])
    );
}

/// A stand-in that answers `--version` and `--list-langs` as the program
/// does, with English data of `data` in the test's directory.
fn installed(stand_in: &StandIn, version: &str, listed: &str, data: &[u8]) -> PathBuf {
    std::fs::write(stand_in.directory.join("eng.traineddata"), data).expect("the data is written");
    stand_in.program(&format!(
        "case \"$1\" in\n--version) printf '{version}\\n leptonica-1.85.0\\n' ;;\n--list-langs) printf '{listed}\\neng\\n' ;;\nesac"
    ))
}

#[tokio::test]
async fn the_stamp_is_the_program_s_version_and_the_first_of_its_english_data_s_sha256() {
    let stand_in = StandIn::new("stamp").await;
    let listed = format!(
        "List of available languages in \"{}/\" (1):",
        stand_in.directory.display()
    );
    let program = installed(&stand_in, "tesseract 5.5.1", &listed, b"english");
    let engine = TesseractEngine::running(program)
        .await
        .expect("the stamp is measured");
    // sha256("english") is f5c0d6...
    let digest: String = Sha256::digest(b"english")
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(engine.stamp(), format!("tesseract-5.5.1+eng-{digest}"));
}

#[tokio::test]
async fn a_program_that_does_not_say_its_version_or_where_its_data_is_fails() {
    let stand_in = StandIn::new("unstamped").await;
    let listed = format!(
        "List of available languages in \"{}/\" (1):",
        stand_in.directory.display()
    );
    for (version, listed, said) in [
        (
            "Tesseract Open Source OCR Engine",
            listed.as_str(),
            "--version` did not begin",
        ),
        ("tesseract ", listed.as_str(), "--version` did not begin"),
        ("tesseract 5.5.1", "eng", "--list-langs` did not begin"),
        (
            "tesseract 5.5.1",
            "List of available languages in \"\" (1):",
            "--list-langs` did not begin",
        ),
    ] {
        let program = installed(&stand_in, version, listed, b"english");
        let why = failure(TesseractEngine::running(program).await);
        assert!(why.contains(said), "{version} {listed}: {why}");
    }
    // The data is not where the program says it is.
    let program = installed(
        &stand_in,
        "tesseract 5.5.1",
        "List of available languages in \"/nowhere/\" (1):",
        b"english",
    );
    let why = failure(TesseractEngine::running(program).await);
    assert!(
        why.contains("/nowhere/eng.traineddata does not read"),
        "{why}"
    );
}
