//! How each model's limits are learned that the table states, and what is
//! logged of it: of each provider a model catalogue tells of.

use serde_json::{Map, json};
use xynolog::protocol_data::worker_messages;
use xynolog::types::InferenceProvider;
use xynolog_logging::testing::{line_of, logged_by, logging};

use crate::{cases, catalogued, facts_of, hosted, played_on, protocol, provider_of};

/// What this test logs is read by the next one.
#[tokio::test(start_paused = true)]
async fn a_models_limits_are_learned_as_each_case_says() {
    logging();
    for case in cases().limits {
        played_on!(provider_of(&case.model), &case.name, P => catalogued::learns::<P>(&case).await);
    }
}

#[test]
fn what_is_logged_of_a_models_limits_is_what_each_case_says() {
    let rows = worker_messages(&protocol())
        .expect("the Worker's messages")
        .logged;
    let mut stated = Vec::new();
    for case in cases().limits {
        played_on!(provider_of(&case.model), &case.name, P => {
            assert_eq!(provider_of(&case.model), <P as hosted::Provider>::PROVIDER);
            for name in &case.logged {
                let row = rows.iter().find(|row| row.name == *name).expect("the table's row");
                // The catalogue's, whatever less of it the model reads (M8).
                let window = facts_of(&case.model).context_tokens.to_string();
                let facts = [("model", &*case.model), ("contextTokens", &*window)];
                stated.push(line_of(row, &facts, Map::new()));
            }
        });
    }
    let mut written = logged_by("limits::a_models_limits_are_learned_as_each_case_says");
    written.retain(|line| line["level"] != json!("debug"));
    assert_eq!(written, stated);
}
