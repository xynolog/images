//! What a test logs, read back, for the tests of a crate that logs through
//! this one.
//!
//! A line goes to the stdout of the whole process, past the capture of a
//! test's own output, and the logger is initialized once for the process. So
//! a test whose lines are read begins with `logging`, and the test that reads
//! them runs it again by its name, alone in a process of its own
//! (`logged_by`). What it logged is compared with the rows Protocol states of
//! a service's lines (`line_of`).

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Once;

use serde_json::{Map, Value, json};
use xynolog::types::{LogFormat, LogLevel, SmelterMessagesLoggedItem};

use crate::initialize;

const UNCAPTURED: &str = "--nocapture";

/// Log the lines of the test that calls this, at every level, where its
/// output is asked for: `logged_by` asks for it.
pub fn logging() {
    static INITIALIZED: Once = Once::new();
    if std::env::args().any(|argument| argument == UNCAPTURED) {
        INITIALIZED.call_once(|| initialize(LogLevel::Debug, LogFormat::Json));
    }
}

/// The lines the test named `test` of this test's binary logs, in order,
/// each without when it was written. It is run again, and passes.
pub fn logged_by(test: &str) -> Vec<Map<String, Value>> {
    let binary = std::env::current_exe().expect("a test's binary has a path");
    let ran = Command::new(binary)
        // With one thread a test's name is written on the line its output begins on.
        .args(["--exact", test, UNCAPTURED, "--test-threads=2"])
        .output()
        .expect("a test's binary runs again");
    let written = String::from_utf8(ran.stdout).expect("a test writes UTF-8");
    assert!(
        ran.status.success() && written.contains("test result: ok. 1 passed;"),
        "{test}, run alone, is not one test that passes:\n{written}\n{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    written
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(|line| {
            let mut line: Map<String, Value> =
                serde_json::from_str(line).expect("a line logged as JSON is an object");
            line.remove("timestamp").expect("a line says when it was");
            line
        })
        .collect()
}

/// The line `row` states, as `logged_by` reads one: its level, its message,
/// each of its fields with its names filled from `facts`, and the facts it
/// carries beside them, which are `carried`.
pub fn line_of(
    row: &SmelterMessagesLoggedItem,
    facts: &[(&str, &str)],
    carried: Map<String, Value>,
) -> Map<String, Value> {
    assert_eq!(
        carried.keys().collect::<BTreeSet<_>>(),
        row.carries.iter().collect::<BTreeSet<_>>(),
        "{}: what it carries",
        row.name
    );
    let mut line = Map::new();
    line.insert("level".to_owned(), json!(row.level.as_str()));
    line.insert("message".to_owned(), json!(row.message));
    for (field, form) in &row.fields {
        line.insert(field.clone(), json!(filled(form, facts)));
    }
    line.extend(carried);
    line
}

/// `form`, each `{name}` in it filled from `facts`.
fn filled(form: &str, facts: &[(&str, &str)]) -> String {
    let mut text = String::new();
    let mut rest = form;
    while let Some((before, named)) = rest.split_once('{') {
        let (name, after) = named
            .split_once('}')
            .unwrap_or_else(|| panic!("{form} opens a name it does not close"));
        let (_, fact) = facts
            .iter()
            .find(|(known, _)| *known == name)
            .unwrap_or_else(|| panic!("{form} names {name}, which no fact fills"));
        text.push_str(before);
        text.push_str(fact);
        rest = after;
    }
    text.push_str(rest);
    text
}
