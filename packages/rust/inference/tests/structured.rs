//! Reading a model's reply as the array it was asked for, as Python's drivers
//! and mock read one (`test_ollama.py`, `test_anthropic_structured.py`,
//! `test_mock.py`): an array is its elements, and anything else fails in
//! Protocol's words, carrying why the model stopped, and keeping the parser's
//! failure as its source where there was one.

use std::error::Error;

use serde_json::json;
use xynolog::service_texts::{
    worker_messages_details_not_array, worker_messages_details_not_json,
    worker_messages_errors_unreadable,
};
use xynolog_inference::structured::read_array;

#[test]
fn an_array_is_read_as_its_elements() {
    assert_eq!(
        read_array(r#"[{"exact":"Paris"}]"#, "end_turn").expect("an array is read"),
        vec![json!({"exact": "Paris"})]
    );
}

#[test]
fn an_empty_array_is_an_answer() {
    // "The model found nothing" is a result, and does not fail.
    assert_eq!(
        read_array("[]", "end_turn").expect("an empty array is read"),
        Vec::<serde_json::Value>::new()
    );
}

#[test]
fn json_that_is_not_an_array_could_not_be_read_and_says_what_it_is() {
    for (text, kind) in [
        (r#"{"entities": []}"#, "object"),
        (r#""Paris""#, "string"),
        ("12", "number"),
        ("true", "boolean"),
        ("null", "null"),
    ] {
        let unread = read_array(text, "end_turn").expect_err(text);
        assert_eq!(
            unread.to_string(),
            worker_messages_errors_unreadable(&worker_messages_details_not_array(kind), "end_turn"),
            "{text}"
        );
        assert_eq!(unread.stop_reason, "end_turn", "{text}");
        // It parsed: nothing failed beneath it.
        assert!(unread.source().is_none(), "{text}: {:?}", unread.source());
    }
}

#[test]
fn text_that_is_no_json_could_not_be_read() {
    for text in [
        "I found three passages.",
        // An invalid escape.
        r#"[{"exact":"\Villiam Crookes","entityType":"Person"},{"exact":""#,
        // A bare NaN or infinity is no JSON (RFC 8259 § 6), nor a raw control character in a string (§ 7),
        // nor a number past the greatest double: the Python SDK refuses each, and so is it here.
        "[NaN]",
        "[Infinity]",
        "[-Infinity]",
        "[\"a\u{1}b\"]",
        "[1e400]",
        "",
    ] {
        let unread = read_array(text, "end_turn").expect_err(text);
        assert_eq!(
            unread.to_string(),
            worker_messages_errors_unreadable(&worker_messages_details_not_json(), "end_turn"),
            "{text}"
        );
        assert!(
            unread
                .source()
                .and_then(|cause| cause.downcast_ref::<serde_json::Error>())
                .is_some(),
            "{text}: the parser's failure is kept as the source"
        );
    }
}

#[test]
fn a_reply_cut_off_by_the_budget_carries_the_stop_reason_max_tokens() {
    // The same request is cut off the same way again, which the stop reason lets a worker know.
    let unread = read_array(r#"[{"exact":"William Crookes","entityTy"#, "max_tokens")
        .expect_err("a reply cut off is no JSON");
    assert_eq!(unread.stop_reason, "max_tokens");
    assert_eq!(
        unread.to_string(),
        worker_messages_errors_unreadable(&worker_messages_details_not_json(), "max_tokens")
    );
}

#[test]
fn a_reply_with_no_stop_reason_carries_the_one_its_driver_gives_it() {
    // `unknown` is what a worker reads to leave the failure unclassified.
    let unread = read_array(r#"entity: Cedar County ("the Society"#, "unknown")
        .expect_err("prose is no JSON");
    assert_eq!(unread.stop_reason, "unknown");
    assert_eq!(
        unread.to_string(),
        worker_messages_errors_unreadable(&worker_messages_details_not_json(), "unknown")
    );
}
