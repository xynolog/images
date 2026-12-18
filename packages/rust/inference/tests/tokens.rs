//! The tokens a provider says a generation cost, as Python's drivers answer
//! them (`test_ollama.py`, `test_anthropic.py`): a usage where the provider
//! counted both, and none where it did not.

use serde_json::{Value, json};
use xynolog_inference::client::TokenUsage;
use xynolog_inference::tokens::Counts;

fn anthropic(stated: &Value) -> Counts {
    Counts::read(Some(stated), "input_tokens", "output_tokens")
}

#[test]
fn the_tokens_are_a_usage_where_the_provider_counted_both() {
    let counts = anthropic(&json!({"input_tokens": 412, "output_tokens": 57}));
    assert_eq!(
        counts,
        Counts {
            input: Some(412),
            output: Some(57)
        }
    );
    assert_eq!(
        counts.usage(),
        Some(TokenUsage {
            input_tokens: 412,
            output_tokens: 57
        })
    );
}

#[test]
fn each_provider_names_its_counts_as_its_driver_says() {
    // Where Ollama states them, beside the rest of its reply.
    let stated = json!({"response": "[]", "done_reason": "stop", "prompt_eval_count": 412, "eval_count": 57});
    assert_eq!(
        Counts::read(Some(&stated), "prompt_eval_count", "eval_count").usage(),
        Some(TokenUsage {
            input_tokens: 412,
            output_tokens: 57
        })
    );
}

#[test]
fn no_usage_is_answered_where_the_provider_did_not_count_both() {
    // Not known is not nothing: a zero would say the call cost nothing.
    for (stated, counts) in [
        (json!({}), Counts::default()),
        (
            json!({"input_tokens": 412}),
            Counts {
                input: Some(412),
                output: None,
            },
        ),
        (
            json!({"output_tokens": 57}),
            Counts {
                input: None,
                output: Some(57),
            },
        ),
    ] {
        assert_eq!(anthropic(&stated), counts, "{stated}");
        assert_eq!(anthropic(&stated).usage(), None, "{stated}");
    }
}

#[test]
fn what_is_not_an_object_states_no_counts() {
    assert_eq!(
        Counts::read(None, "input_tokens", "output_tokens"),
        Counts::default()
    );
    for stated in [json!([412, 57]), json!("412"), json!(null)] {
        assert_eq!(anthropic(&stated), Counts::default(), "{stated}");
    }
}

#[test]
fn what_is_not_a_count_of_tokens_is_not_read_as_one() {
    for count in [
        json!(true),
        json!("412"),
        json!(412.5),
        json!(412.0),
        json!(null),
        json!(-1),
    ] {
        let stated = json!({"input_tokens": count, "output_tokens": 57});
        assert_eq!(
            anthropic(&stated),
            Counts {
                input: None,
                output: Some(57)
            },
            "{stated}"
        );
    }
}

#[test]
fn a_count_of_none_is_a_count() {
    // A provider that says it wrote nothing has said what it cost.
    assert_eq!(
        anthropic(&json!({"input_tokens": 12, "output_tokens": 0})).usage(),
        Some(TokenUsage {
            input_tokens: 12,
            output_tokens: 0
        })
    );
}
