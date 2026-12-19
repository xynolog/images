//! The values this crate restates from Python's `xynolog_service`
//! (shared/python/service), held equal to Python's while both stand.
//!
//! No table of Protocol owns them, so the Python module that states each is
//! its source. Each is read there as text, and Python is never imported. A
//! value the source no longer states as it is read here fails, so a name
//! Python changes breaks this census and does not pass it.
//!
//! This census is deleted with Python's `xynolog_service`, after the
//! Librarian's port: from then on the values here are the only ones.

use crate::connect::CONNECT_WITHIN;
use crate::health::HEAD_WITHIN;
use crate::until_answered::UNTIL_THE_ARCHIVIST_ANSWERS;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use xynolog::types::RetryBudget;

/// What `module` of `xynolog_service` assigns to `name`, as it is written:
/// the text after `name: Final = `, on the one line that begins so.
fn stated(module: &str, name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../shared/python/service/src/xynolog_service")
        .join(format!("{module}.py"));
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|failure| panic!("{} is not read: {failure}", path.display()));
    let assigned = format!("{name}: Final = ");
    let lines: Vec<&str> = source
        .lines()
        .filter_map(|line| line.strip_prefix(&assigned))
        .collect();
    let [value] = lines[..] else {
        panic!(
            "{module}.py assigns `{name}` {} times, where the census reads it once: has Python renamed it?",
            lines.len()
        );
    };
    value.trim().to_owned()
}

/// A whole number as Python writes it, `_` between its digits or not.
fn whole(module: &str, name: &str, text: &str) -> u64 {
    text.replace('_', "")
        .parse()
        .unwrap_or_else(|_| panic!("{module}.{name} is no whole number: {text}"))
}

/// A number of seconds as Python writes it, whole or not.
fn seconds(module: &str, name: &str, text: &str) -> Duration {
    let seconds: f64 = text
        .replace('_', "")
        .parse()
        .unwrap_or_else(|_| panic!("{module}.{name} is no number of seconds: {text}"));
    Duration::from_secs_f64(seconds)
}

/// A `RetryBudget(...)` as Python writes it, each member by its keyword.
fn budget(module: &str, name: &str, text: &str) -> RetryBudget {
    let arguments = text
        .strip_prefix("RetryBudget(")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_else(|| panic!("{module}.{name} is no RetryBudget: {text}"));
    let given: BTreeMap<&str, u64> = arguments
        .split(',')
        .map(|argument| {
            let (keyword, value) = argument
                .split_once('=')
                .unwrap_or_else(|| panic!("{module}.{name} gives a member by no keyword: {text}"));
            (keyword.trim(), whole(module, name, value.trim()))
        })
        .collect();
    let member = |keyword: &str| {
        *given
            .get(keyword)
            .unwrap_or_else(|| panic!("{module}.{name} gives no `{keyword}`: {text}"))
    };
    assert_eq!(
        given.len(),
        3,
        "{module}.{name} gives members the census does not read: {text}"
    );
    RetryBudget {
        attempts: member("attempts"),
        initial_delay_ms: member("initial_delay_ms"),
        max_delay_ms: member("max_delay_ms"),
    }
}

#[test]
fn each_value_restated_from_python_is_the_value_python_states() {
    let mut differing = Vec::new();
    let mut compare = |what: &str, rust: String, python: String| {
        if rust != python {
            differing.push(format!("{what}: Rust has {rust}, Python {python}"));
        }
    };

    let (module, name) = ("until_answered", "UNTIL_THE_ARCHIVIST_ANSWERS");
    compare(
        "until_answered::UNTIL_THE_ARCHIVIST_ANSWERS",
        format!("{UNTIL_THE_ARCHIVIST_ANSWERS:?}"),
        format!("{:?}", budget(module, name, &stated(module, name))),
    );
    let (module, name) = ("connect", "_CONNECT_SECONDS");
    compare(
        "connect::CONNECT_WITHIN",
        format!("{CONNECT_WITHIN:?}"),
        format!("{:?}", seconds(module, name, &stated(module, name))),
    );
    let (module, name) = ("health", "_HEAD_SECONDS");
    compare(
        "health::HEAD_WITHIN",
        format!("{HEAD_WITHIN:?}"),
        format!("{:?}", seconds(module, name, &stated(module, name))),
    );

    assert!(
        differing.is_empty(),
        "values restated from Python's xynolog_service differ from it:\n{}",
        differing.join("\n")
    );
}
