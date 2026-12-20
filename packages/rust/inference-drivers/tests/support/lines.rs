//! Which lines of Protocol's `worker/messages` a provider's driver is to
//! log (WORKER-SERVICE.md O2).

use std::collections::BTreeSet;

use serde_json::json;
use xynolog::types::{InferenceProvider, SmelterMessagesLoggedItem};

/// The lines that state a model and that no driver logs: the service that
/// asked the driver does.
const OF_A_SERVICE: [&str; 1] = ["generation-out-of-time"];

/// The name of each of `rows` that a driver of `provider` is to log: every
/// one that states a model, but for a service's own, another provider's,
/// which begins with that provider's name, and `never`, which no answer of
/// this provider's comes to. So a line the table gains is one a driver's
/// test fails for until it is written, or said never to be.
pub fn of_a_driver<'a>(
    rows: &'a [SmelterMessagesLoggedItem],
    provider: InferenceProvider,
    never: &[&str],
) -> BTreeSet<&'a str> {
    for name in OF_A_SERVICE.iter().chain(never) {
        assert!(
            rows.iter().any(|row| row.name == *name),
            "the table has no row {name}"
        );
    }
    rows.iter()
        .filter(|row| row.fields.contains_key("model"))
        .map(|row| row.name.as_str())
        .filter(|name| !OF_A_SERVICE.contains(name) && !never.contains(name))
        .filter(|name| {
            let first = name.split('-').next().expect("a name has a first word");
            serde_json::from_value::<InferenceProvider>(json!(first))
                .map_or(true, |named| named == provider)
        })
        .collect()
}
