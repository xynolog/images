//! What is made of each answer the table states, and what is counted and
//! logged of it: of each provider a model catalogue tells of.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use xynolog::protocol_data::worker_messages;
use xynolog::types::InferenceProvider;
use xynolog_logging::testing::{logged_by, logging};

use crate::catalogue::answered_model;
use crate::{CALLS, Counted, cases, counting, google, hosted, is_undriven, played_on};
use crate::{catalogued, protocol, provider_of};

/// The counter of tokens, and the attribute that says which way each went.
const TOKENS: [&str; 2] = ["xynolog.inference.tokens", "inference.direction"];

/// What this test logs is read by the next one.
#[tokio::test(start_paused = true)]
async fn an_answer_is_read_and_counted_as_each_case_says() {
    logging();
    let counting = counting();
    let mut outcomes = Counted::new();
    let mut tokens = Counted::new();
    for case in cases().answers {
        let provider = provider_of(&case.model);
        played_on!(provider, &case.name, P => {
            catalogued::reads::<P>(&case).await;
            let of_it = (provider.as_str().to_owned(), answered_model(&case));
            let outcome = if case.failure.is_none() { "success" } else { "error" };
            outcomes.insert(of_it.clone(), BTreeMap::from([(outcome.to_owned(), 1)]));
            let counted = [("input", case.input_tokens), ("output", case.output_tokens)];
            let counted = counted.into_iter().filter_map(|(direction, count)| {
                Some((direction.to_owned(), count?.try_into().expect("a count")))
            });
            let counted: BTreeMap<String, u64> = counted.collect();
            if !counted.is_empty() {
                tokens.insert(of_it, counted);
            }
        });
    }
    assert_eq!(counting.held(CALLS, "answered-"), outcomes);
    assert_eq!(counting.held(TOKENS, "answered-"), tokens);
}

#[test]
fn an_answer_is_logged_as_each_case_says() {
    let rows = worker_messages(&protocol())
        .expect("the Worker's messages")
        .logged;
    let lines = logged_by("answers::an_answer_is_read_and_counted_as_each_case_says");
    for case in cases().answers {
        played_on!(provider_of(&case.model), &case.name, P => {
            assert_eq!(provider_of(&case.model), <P as hosted::Provider>::PROVIDER);
            let model = json!(answered_model(&case));
            // The table states no line at `debug`.
            let of_it: Vec<_> = lines
                .iter()
                .filter(|line| line["model"] == model && line["level"] != "debug")
                .collect();
            assert_eq!(of_it.len(), case.logged.len(), "{}: {of_it:?}", case.name);
            for (line, name) in of_it.into_iter().zip(&case.logged) {
                let row = rows.iter().find(|row| row.name == *name).expect("the table's row");
                let facts: BTreeSet<_> = row.fields.keys().chain(&row.carries).collect();
                let stated = (json!(row.level.as_str()), json!(row.message));
                assert_eq!((line["level"].clone(), line["message"].clone()), stated, "{}", case.name);
                let of_the_line = |fact: &&String| !["level", "message"].contains(&&***fact);
                assert_eq!(line.keys().filter(of_the_line).collect::<BTreeSet<_>>(), facts, "{}", case.name);
            }
        });
    }
}
