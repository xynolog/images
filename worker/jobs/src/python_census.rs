//! The values this crate restates from the Python Worker
//! (worker/src/xynolog_worker), held equal to Python's while both stand.
//!
//! No table of Protocol owns them, but for the two times a call to a model
//! keeps: this crate takes those from the SDK, and Python's are held to them.
//! Of the others the Python module that states each is the source. Each is
//! read there as text, and Python is never imported. A value the source no
//! longer states as it is read here fails, so a name Python changes breaks
//! this census and does not pass it.
//!
//! This census is deleted with the Python Worker: from then on the values
//! here are the only ones.

use std::path::Path;

use xynolog::timing::{INFERENCE_HEARTBEAT, INFERENCE_TIMEOUT};

use crate::generation::MAX_OUTPUT_BYTES;
use crate::generation::document::DEFAULT_TEMPERATURE;
use crate::generation::pdf::MAX_COMPILE_REPAIRS;
use crate::generation::prompt::{
    RESOURCE_CONTENT_CAP, SEMANTIC_MATCH_CODE_POINTS, SEMANTIC_MATCH_LIMIT,
};
use crate::languages::ENGLISH;
use crate::mark::unit::{COUNT_MAX_TOKENS, DETECTION_TEMPERATURE};

/// What `module` assigns to `name`, as it is written: the text after
/// `name: Final = `, on the one line that begins so.
fn stated(module: &str, name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../src/xynolog_worker")
        .join(module);
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|failure| panic!("{} is not read: {failure}", path.display()));
    let assigned = format!("{name}: Final = ");
    let lines: Vec<&str> = source
        .lines()
        .filter_map(|line| line.strip_prefix(&assigned))
        .collect();
    let [value] = lines[..] else {
        panic!(
            "{module} assigns `{name}` {} times, where the census reads it once: has Python renamed it?",
            lines.len()
        );
    };
    value.to_owned()
}

/// The number `module` assigns to `name`, written as one or as a product.
fn number(module: &str, name: &str) -> f64 {
    stated(module, name)
        .split(" * ")
        .map(|factor| -> f64 {
            factor
                .parse()
                .unwrap_or_else(|_| panic!("{module} states `{name}` as no number: {factor}"))
        })
        .product()
}

#[test]
fn each_value_restated_from_python_is_the_value_python_states() {
    const GENERATION: &str = "generation/resource_generation.py";
    for (module, name, here) in [
        (
            "inference_call.py",
            "INFERENCE_TIMEOUT_SECONDS",
            INFERENCE_TIMEOUT.as_secs_f64(),
        ),
        (
            "inference_call.py",
            "INFERENCE_HEARTBEAT_SECONDS",
            INFERENCE_HEARTBEAT.as_secs_f64(),
        ),
        (
            "detection/chunk_plan.py",
            "DETECTION_TEMPERATURE",
            DETECTION_TEMPERATURE,
        ),
        (
            "detection/entity_extractor.py",
            "COUNT_MAX_TOKENS",
            COUNT_MAX_TOKENS as f64,
        ),
        (GENERATION, "DEFAULT_TEMPERATURE", DEFAULT_TEMPERATURE),
        (
            GENERATION,
            "RESOURCE_CONTENT_CAP",
            RESOURCE_CONTENT_CAP as f64,
        ),
        (
            GENERATION,
            "SEMANTIC_MATCH_LIMIT",
            SEMANTIC_MATCH_LIMIT as f64,
        ),
        (
            GENERATION,
            "SEMANTIC_MATCH_CODE_POINTS",
            SEMANTIC_MATCH_CODE_POINTS as f64,
        ),
        (
            "generation/typst.py",
            "MAX_COMPILE_REPAIRS",
            MAX_COMPILE_REPAIRS as f64,
        ),
        ("processors.py", "MAX_OUTPUT_BYTES", MAX_OUTPUT_BYTES as f64),
    ] {
        assert_eq!(here, number(module, name), "{name}");
    }
    assert_eq!(
        stated("processors.py", "_ENGLISH"),
        format!("\"{ENGLISH}\"")
    );
}
