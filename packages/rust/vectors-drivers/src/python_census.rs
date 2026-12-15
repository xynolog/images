//! The values this crate restates from Python's `xynolog_vectors`
//! (shared/python/vectors), held equal to Python's while both stand.
//!
//! No table of Protocol owns them, so the Python module that states each is
//! its source. Each is read there as text, and Python is never imported. A
//! value the source no longer states as it is read here fails, so a name
//! Python changes breaks this census and does not pass it. The values the
//! concepts restate are `xynolog-vectors`' census. It is built with every
//! driver's feature on, as CI's tests are.
//!
//! This census is deleted with Python's `xynolog_vectors`, after the
//! Librarian's port: from then on the values here are the only ones.

use crate::qdrant::{
    ALIKE_AT_ONCE, ANSWER_WITHIN, NOT_THERE, NOTHING, PAYLOAD_PAGE, REACH_WITHIN, VECTOR_PAGE, WAIT,
};
use crate::requests;
use std::path::Path;
use std::time::Duration;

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

/// A number as Python writes it, whole or not.
fn number(module: &str, name: &str, text: &str) -> f64 {
    text.replace('_', "")
        .parse()
        .unwrap_or_else(|_| panic!("{module}.{name} is no number: {text}"))
}

/// A number of seconds as Python writes it, whole or not.
fn seconds(module: &str, name: &str, text: &str) -> Duration {
    Duration::from_secs_f64(number(module, name, text))
}

/// A string as Python writes it between double quotes.
fn quoted(module: &str, name: &str, text: &str) -> String {
    text.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or_else(|| panic!("{module}.{name} is no string: {text}"))
        .to_owned()
}

/// A tuple of numbers as Python writes it: `(0.0,)` is a tuple of one.
fn numbers(module: &str, name: &str, text: &str) -> Vec<f64> {
    text.strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_else(|| panic!("{module}.{name} is no tuple: {text}"))
        .split(',')
        .map(str::trim)
        .filter(|element| !element.is_empty())
        .map(|element| number(module, name, element))
        .collect()
}

/// A dictionary of one string to a string as Python writes it, as the
/// query it makes of a request: `{"wait": "true"}` is `wait=true`.
fn query(module: &str, name: &str, text: &str) -> String {
    let inner = text
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .unwrap_or_else(|| panic!("{module}.{name} is no dictionary: {text}"));
    assert!(
        !inner.contains(','),
        "{module}.{name} has more than one member, where the census reads one: {text}"
    );
    let (key, value) = inner
        .split_once(':')
        .unwrap_or_else(|| panic!("{module}.{name} has no member: {text}"));
    format!(
        "{}={}",
        quoted(module, name, key.trim()),
        quoted(module, name, value.trim())
    )
}

/// An `httpx.Timeout(...)` as Python writes it: first the time a whole
/// request may take, `None` for no limit, then, by its keyword, the time to
/// connect, a number or the name of one `_slices` states.
fn timeout(module: &str, name: &str, text: &str) -> (Option<Duration>, Duration) {
    let inner = text
        .strip_prefix("httpx.Timeout(")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_else(|| panic!("{module}.{name} is no httpx.Timeout: {text}"));
    let [whole_request, connect] = inner.split(',').map(str::trim).collect::<Vec<_>>()[..] else {
        panic!("{module}.{name} gives other than the two times the census reads: {text}");
    };
    let whole_request = match whole_request {
        "None" => None,
        given => Some(seconds(module, name, given)),
    };
    let connect = connect
        .strip_prefix("connect=")
        .unwrap_or_else(|| panic!("{module}.{name} gives no `connect` second: {text}"));
    let connect = match connect.replace('_', "").parse::<f64>() {
        Ok(given) => Duration::from_secs_f64(given),
        Err(_) => seconds("_slices", connect, &stated("_slices", connect)),
    };
    (whole_request, connect)
}

#[test]
fn each_value_restated_from_python_is_the_value_python_states() {
    let mut differing = Vec::new();
    let mut compare = |what: &str, rust: String, python: String| {
        if rust != python {
            differing.push(format!("{what}: Rust has {rust}, Python {python}"));
        }
    };

    let (module, name) = ("_dimensions", "PROBE");
    compare(
        "requests::PROBE",
        requests::PROBE.to_owned(),
        quoted(module, name, &stated(module, name)),
    );
    let (module, name) = ("_slices", "CONNECT_SECONDS");
    compare(
        "requests::REACH_WITHIN",
        format!("{:?}", requests::REACH_WITHIN),
        format!("{:?}", seconds(module, name, &stated(module, name))),
    );
    // The providers' client sets no time on a whole request: the table's
    // `requestSeconds` bounds one, from its turn.
    for module in ["ollama", "voyage"] {
        let name = "_TIMEOUT";
        compare(
            &format!("{module}: no time on a whole request, and requests::REACH_WITHIN"),
            format!("{:?}", (None::<Duration>, requests::REACH_WITHIN)),
            format!("{:?}", timeout(module, name, &stated(module, name))),
        );
    }
    let (module, name) = ("qdrant", "_TIMEOUT");
    compare(
        "qdrant::ANSWER_WITHIN and qdrant::REACH_WITHIN",
        format!("{:?}", (Some(ANSWER_WITHIN), REACH_WITHIN)),
        format!("{:?}", timeout(module, name, &stated(module, name))),
    );
    let (module, name) = ("qdrant", "_NOTHING");
    compare(
        "qdrant::NOTHING",
        format!("{NOTHING:?}"),
        format!("{:?}", numbers(module, name, &stated(module, name))),
    );
    let (module, name) = ("qdrant", "_WAIT");
    compare(
        "qdrant::WAIT",
        WAIT.to_owned(),
        query(module, name, &stated(module, name)),
    );
    let (module, name) = ("qdrant", "_NOT_THERE");
    compare(
        "qdrant::NOT_THERE",
        NOT_THERE.as_u16().to_string(),
        whole(module, name, &stated(module, name)).to_string(),
    );
    let (module, name) = ("qdrant", "_ALIKE_AT_ONCE");
    compare(
        "qdrant::ALIKE_AT_ONCE",
        ALIKE_AT_ONCE.to_string(),
        whole(module, name, &stated(module, name)).to_string(),
    );
    let (module, name) = ("qdrant", "_PAYLOAD_PAGE");
    compare(
        "qdrant::PAYLOAD_PAGE",
        PAYLOAD_PAGE.to_string(),
        whole(module, name, &stated(module, name)).to_string(),
    );
    let (module, name) = ("qdrant", "_VECTOR_PAGE");
    compare(
        "qdrant::VECTOR_PAGE",
        VECTOR_PAGE.to_string(),
        whole(module, name, &stated(module, name)).to_string(),
    );

    assert!(
        differing.is_empty(),
        "values restated from Python's xynolog_vectors differ from it:\n{}",
        differing.join("\n")
    );
}
