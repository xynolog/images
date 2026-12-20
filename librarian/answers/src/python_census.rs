//! The values this crate restates from the Python Librarian
//! (librarian/src/xynolog_librarian), held equal to Python's while both
//! stand.
//!
//! Protocol's tables state these in prose or not at all, so no case of one
//! fails when a value here drifts, and the Python module that states each is
//! its source. Each is read there as text, and Python is never imported. A
//! value the source no longer states as it is read here fails, so a name
//! Python changes breaks this census and does not pass it.
//!
//! This census is deleted with the Python Librarian: from then on the values
//! here are the only ones.

use std::path::Path;
use std::time::Duration;

use crate::annotation_gather::{SIMILAR, WINDOW};
use crate::gathering::LIKE_ENOUGH;
use crate::knowledge_graph::{LARGEST_DEPTH, LEAST_DEPTH, PAUSES, RESOURCE_CEILING, SIGNAL_WITHIN};
use crate::limit::LEAST_LIMIT;
use crate::progress::{KEPT_FOR, SWEPT_EVERY};
use crate::reference_search::{MOST_BY_ENTITY_TYPE, MOST_BY_NAME, MOST_HITS, WEAKEST_HIT};
use crate::referenced_by::PAGE_LIMIT;

/// What `module` of `xynolog_librarian` assigns to `name`, as it is written:
/// the text after `name: Final = `, on the one line that begins so.
fn stated(module: &str, name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../src/xynolog_librarian")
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
    value.to_owned()
}

/// A number as Python writes it, whole or not, and as a product or not.
fn number(text: &str) -> f64 {
    text.split(" * ")
        .map(|factor| {
            factor.parse::<f64>().unwrap_or_else(|_| {
                panic!("Python states no number where the census reads one: {text}")
            })
        })
        .product()
}

#[test]
fn the_waits_for_the_graph_are_python_s() {
    let signal = Duration::from_secs_f64(number(&stated("knowledge_graph", "_SIGNAL_SECONDS")));
    assert_eq!(SIGNAL_WITHIN, signal);

    let pauses: Vec<Duration> = stated("knowledge_graph", "_PAUSES_SECONDS")
        .trim_matches(['(', ')'])
        .split(", ")
        .map(|pause| Duration::from_secs_f64(number(pause)))
        .collect();
    assert_eq!(PAUSES.as_slice(), pauses);
}

#[test]
fn how_long_a_fold_keeps_an_entry_is_python_s() {
    let of = |name: &str| Duration::from_secs_f64(number(&stated("progress", name)));
    assert_eq!(KEPT_FOR, of("_KEPT_SECONDS"));
    assert_eq!(SWEPT_EVERY, of("_SWEEP_SECONDS"));
}

#[test]
fn the_bounds_of_a_graph_are_python_s() {
    let of = |name: &str| number(&stated("knowledge_graph", name));
    assert_eq!(LEAST_DEPTH as f64, of("LEAST_DEPTH"));
    assert_eq!(LARGEST_DEPTH as f64, of("LARGEST_DEPTH"));
    assert_eq!(RESOURCE_CEILING as f64, of("RESOURCE_CEILING"));
}

#[test]
fn what_a_reference_search_asks_for_at_most_is_python_s() {
    let of = |name: &str| number(&stated("reference_search", name));
    assert_eq!(MOST_BY_NAME as f64, of("MOST_BY_NAME"));
    assert_eq!(MOST_BY_ENTITY_TYPE as f64, of("MOST_BY_ENTITY_TYPE"));
    assert_eq!(MOST_HITS as f64, of("MOST_HITS"));
    assert_eq!(WEAKEST_HIT, of("WEAKEST_HIT"));
    assert_eq!(
        f64::from(LEAST_LIMIT),
        number(&stated("limit", "LEAST_LIMIT"))
    );
}

#[test]
fn how_long_a_page_of_what_refers_to_a_resource_is_where_nothing_is_stated_is_python_s() {
    let of = number(&stated("referenced_by", "_PAGE_LIMIT"));
    assert_eq!(f64::from(PAGE_LIMIT), of);
}

#[test]
fn what_a_gather_takes_where_nothing_is_stated_and_what_it_asks_the_index_for_are_python_s() {
    let of = |name: &str| number(&stated("annotation_gather", name));
    assert_eq!(f64::from(WINDOW), of("_WINDOW"));
    assert_eq!(SIMILAR as f64, of("_SIMILAR"));
    assert_eq!(LIKE_ENOUGH, of("LIKE_ENOUGH"));
}
