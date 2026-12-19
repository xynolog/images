//! The values this crate restates from Python's `xynolog_inference`
//! (shared/python/inference), held equal to Python's while both stand.
//!
//! No table of Protocol owns them, so the Python module that states each is
//! its source. Each is read there as text, and Python is never imported. A
//! value the source no longer states as it is read here fails, so a name
//! Python changes breaks this census and does not pass it.
//!
//! This census is deleted with Python's `xynolog_inference`: from then on the
//! values here are the only ones.

use std::path::Path;

use crate::ollama::{DISCOVERY, ESTIMATED_TO_A_SLACK_TOKEN, GENERATION, TEMPLATE_ALLOWANCE};
use crate::requests::Timeouts;

/// What `module` of `xynolog_inference` assigns to `name`, as it is written:
/// the text after `name: Final = `, on the one line that begins so.
fn stated(module: &str, name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../shared/python/inference/src/xynolog_inference")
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

/// `timeouts` as Python writes them: an `httpx.Timeout` of what bounds each
/// read, `None` for no bound, and of the time to connect.
fn as_python_writes(timeouts: Timeouts) -> String {
    let read = timeouts.read.map_or("None".to_owned(), |read| {
        format!("{:?}", read.as_secs_f64())
    });
    format!(
        "httpx.Timeout({read}, connect={:?})",
        timeouts.reach.as_secs_f64()
    )
}

#[test]
fn each_value_the_ollama_driver_restates_is_the_value_python_states() {
    for (name, value) in [
        ("_DISCOVERY_TIMEOUT", as_python_writes(DISCOVERY)),
        ("_GENERATION_TIMEOUT", as_python_writes(GENERATION)),
        (
            "_NUM_CTX_ESTIMATE_SLACK",
            (1.0 / ESTIMATED_TO_A_SLACK_TOKEN as f64).to_string(),
        ),
        (
            "_NUM_CTX_TEMPLATE_ALLOWANCE",
            TEMPLATE_ALLOWANCE.to_string(),
        ),
    ] {
        assert_eq!(value, stated("ollama", name), "{name}");
    }
}
