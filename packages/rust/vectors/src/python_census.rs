//! The values this crate restates from Python's `xynolog_vectors`
//! (shared/python/vectors), held equal to Python's while both stand.
//!
//! No table of Protocol owns them, so the Python module that states each is
//! its source. Each is read there as text, and Python is never imported. A
//! value the source no longer states as it is read here fails, so a name
//! Python changes breaks this census and does not pass it. The values the
//! drivers restate are `xynolog-vectors-drivers`' census.
//!
//! This census is deleted with Python's `xynolog_vectors`, after the
//! Librarian's port: from then on the values here are the only ones.

use crate::embedding::start_budget;
use std::collections::BTreeMap;
use std::path::Path;
use xynolog::types::RetryBudget;

/// What `module` of `xynolog_vectors` assigns to `name`, as it is written:
/// the text after `name: Final = `, on the one line that begins so.
fn stated(module: &str, name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../shared/python/vectors/src/xynolog_vectors")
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

    // Its attempts are the embedding-requests table's `startAgain`, which
    // Python states again: a Python that no longer agrees with the table
    // differs from the Rust too.
    let (module, name) = ("_retry", "EMBEDDING_PROVIDER_RETRY");
    compare(
        "embedding::start_budget",
        format!("{:?}", start_budget()),
        format!("{:?}", budget(module, name, &stated(module, name))),
    );

    assert!(
        differing.is_empty(),
        "values restated from Python's xynolog_vectors differ from it:\n{}",
        differing.join("\n")
    );
}
