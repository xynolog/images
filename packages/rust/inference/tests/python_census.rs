//! What this crate restates from Python's `xynolog_inference`
//! (shared/python/inference), held equal to Python's while both stand.
//!
//! No table of Protocol owns it, so the Python module that states it is its
//! source, read here as text. This census is deleted with Python's
//! `xynolog_inference`.

use std::fs;
use std::path::Path;

use serde_json::json;
use xynolog_inference::catalogue::Effort;

#[test]
fn the_efforts_stand_in_the_order_python_ranks_them_in() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../shared/python/inference/src/xynolog_inference/_effort.py");
    let source = fs::read_to_string(&path)
        .unwrap_or_else(|failure| panic!("{} is not read: {failure}", path.display()));
    // Each rank is two lines of one `match`: `case "low":`, then `return 2`.
    let lines: Vec<&str> = source.lines().map(str::trim).collect();
    let ranked: Vec<(usize, Effort)> = lines
        .iter()
        .zip(&lines[1..])
        .filter_map(|(case, then)| {
            let effort = case.strip_prefix("case \"")?.strip_suffix("\":")?;
            let rank = then.strip_prefix("return ")?;
            Some((
                rank.parse().expect("a rank is a number"),
                serde_json::from_value(json!(effort))
                    .unwrap_or_else(|unknown| panic!("{effort}: {unknown}")),
            ))
        })
        .collect();

    assert_eq!(ranked.len(), Effort::Max as usize + 1, "{ranked:?}");
    for (rank, effort) in ranked {
        assert_eq!(rank, effort as usize, "{effort:?}");
    }
}
