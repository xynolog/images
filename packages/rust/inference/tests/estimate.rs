//! A prompt's tokens against a model's window, before a provider has counted
//! anything, as Python's Ollama driver estimates them (`test_ollama.py`):
//! about four code points to a token, rounded up, and what does not fit with
//! its budget refused.

use xynolog_inference::estimate::{OverWindow, estimate_that_fits};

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
