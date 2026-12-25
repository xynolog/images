//! For tests of what reaches the disk: a test run again in a process of its
//! own, where `strace` sees the system calls it makes or fails them.

use std::path::Path;
use std::process::{Command, Output};

/// Runs the test named `test` again, in a process that `wrapped` starts, whose
/// temporary directory is `at`, and answers how that ended. In that process,
/// this answers nothing.
pub fn again(test: &str, wrapped: &[&str], at: &Path) -> Option<Output> {
    const AGAIN: &str = "in-a-process-of-its-own";
    if std::env::args().any(|argument| argument == AGAIN) {
        return None;
    }
    let ran = Command::new(wrapped[0])
        .args(&wrapped[1..])
        .arg("env")
        .arg(format!("TMPDIR={}", at.display()))
        .arg(std::env::current_exe().expect("this program"))
        // With one thread a test's name is written on the line its output begins on.
        .args(["--exact", "--nocapture", "--test-threads=2", test, AGAIN])
        .output()
        .expect("the program that wraps this one runs");
    Some(ran)
}

/// Whether this is the process [`again`] is called in first, once the test has
/// passed in the other.
pub fn passed_again(test: &str, wrapped: &[&str]) -> bool {
    let Some(ran) = again(test, wrapped, &std::env::temp_dir()) else {
        return false;
    };
    let printed = String::from_utf8_lossy(&ran.stdout);
    assert!(
        ran.status.success() && printed.contains("1 passed"),
        "{printed}{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    true
}

/// A call on a file, or what a test said between two.
#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    /// The call's name, and the path from the directory watched of the file it
    /// is made on, or of the name it gives one.
    Call(String, String),
    Said(String),
}

pub fn call(name: &str, path: &str) -> Seen {
    Seen::Call(name.to_owned(), path.to_owned())
}

/// Says `what` where [`seen`] finds it among the calls.
pub fn say(what: &str) {
    use std::io::Write;
    std::io::stderr()
        .write_all(format!("---{what}---").as_bytes())
        .expect("it is said");
}

/// What a test's process does to the files below `at`, its temporary
/// directory, in order: its writes, its flushes, the names it gives and what
/// it says. `test` names the test, in whose other process this answers
/// nothing.
pub fn seen(test: &str, at: &Path) -> Option<Vec<Seen>> {
    let trace = at.with_extension("trace");
    let watching = [
        "strace",
        "-f",
        "-qq",
        "-y",
        "-e",
        "trace=write,fsync,fdatasync,/^(rename|link)",
        "-o",
        trace.to_str().expect("a path of letters"),
    ];
    let ran = again(test, &watching, at)?;
    assert!(
        ran.status.success(),
        "{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    let lines = std::fs::read_to_string(&trace).expect("the trace is read");
    std::fs::remove_file(&trace).expect("the trace is removed");
    let below = at.to_str().expect("a path of letters");
    let read = |line: &str| {
        let (name, on) = line.split_once('(')?;
        if let Some((_, said)) = on.split_once("\"---") {
            return Some(Seen::Said(said.split_once("---\"")?.0.to_owned()));
        }
        let name = name.rsplit(' ').next()?;
        // A system has several calls that rename, and several that link.
        let naming = ["rename", "link"]
            .into_iter()
            .find(|naming| name.starts_with(naming));
        let (name, path) = match naming {
            Some(naming) => (naming, on.split('"').nth(3)?),
            None => (name, on.split_once('<')?.1.split_once('>')?.0),
        };
        Some(call(name, path.strip_prefix(below)?))
    };
    Some(lines.lines().filter_map(read).collect())
}
