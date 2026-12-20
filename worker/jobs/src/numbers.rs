//! A number as a job's words write one.

use xynolog::json_number;

/// `number` as the prompts the worker service's suite holds a worker to
/// write one, which is as JavaScript writes it: a density of 5 is `5`, and
/// never `5.0`.
pub(crate) fn written(number: f64) -> String {
    json_number::to_string(&number)
        .expect("a job states a number as JSON does, and JSON states no number that is not finite")
}
