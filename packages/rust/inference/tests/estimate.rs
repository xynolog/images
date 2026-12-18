//! A prompt's tokens against a model's window, before a provider has counted
//! anything, as Python's Ollama driver estimates them (`test_ollama.py`):
//! about four code points to a token, rounded up, and what does not fit with
//! its budget refused.

use std::path::Path;

use xynolog::protocol_data::text_chunk_cases;
use xynolog_inference::estimate::{OverWindow, estimate_that_fits};

#[test]
fn a_texts_tokens_are_estimated_as_protocols_chunk_cases_estimate_them() {
    // The worker cuts a text into pieces by the same estimate: one rule, which Protocol's table states.
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let cases = text_chunk_cases(&protocol)
        .expect("the chunk cases are read as their type")
        .cases;
    assert!(
        !cases.is_empty(),
        "the table states no case: this gate reads nothing"
    );
    for case in cases {
        let estimated =
            u64::try_from(case.estimated_tokens).expect("an estimate is no fewer than none");
        assert_eq!(
            estimate_that_fits(&case.text, 0, estimated),
            Ok(estimated),
            "{}",
            case.why
        );
    }
}

#[test]
fn a_prompt_is_about_a_token_for_every_four_code_points_rounded_up() {
    for (prompt, tokens) in [
        ("x".repeat(4000), 1000),
        ("x".repeat(4001), 1001),
        (String::new(), 0),
        // Code points, not UTF-8 bytes nor UTF-16 units: eight emoji are eight code points, two tokens.
        ("\u{1f600}".repeat(8), 2),
    ] {
        assert_eq!(
            estimate_that_fits(&prompt, 100, 8192),
            Ok(tokens),
            "{prompt}"
        );
    }
}

#[test]
fn a_prompt_and_its_budget_may_fill_the_window_exactly() {
    assert_eq!(
        estimate_that_fits(&"x".repeat(24_768), 2000, 8192),
        Ok(6192)
    );
}

#[test]
fn a_prompt_and_answer_over_the_window_are_refused_with_what_was_over() {
    assert_eq!(
        estimate_that_fits(&"x".repeat(40_000), 500, 2048),
        Err(OverWindow {
            prompt_tokens: 10_000,
            max_tokens: 500,
            context_tokens: 2048
        })
    );
    // One token over is over.
    assert_eq!(
        estimate_that_fits(&"x".repeat(6196), 500, 2048),
        Err(OverWindow {
            prompt_tokens: 1549,
            max_tokens: 500,
            context_tokens: 2048
        })
    );
}

#[test]
fn a_budget_past_any_window_is_refused_and_never_wraps() {
    assert_eq!(
        estimate_that_fits("p", u64::MAX, 8192),
        Err(OverWindow {
            prompt_tokens: 1,
            max_tokens: u64::MAX,
            context_tokens: 8192
        })
    );
}
