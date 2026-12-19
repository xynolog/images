//! The lines logged of a model asked something that a reader of a service's
//! output relies on: the rows Protocol states under `logged` in
//! `worker/messages`.
//!
//! Each line is built as a value, at the level and in the message its row
//! states, and written by `Line::write`. Its facts are the row's fields, each
//! in the form the SDK's text of it gives, and the facts the row carries
//! beside them. Here are the lines of a limits report, and the one every
//! driver says alike; a line that is one provider's is its driver's, through
//! `Line::of`.

use std::sync::LazyLock;

use serde_json::{Map, Value, json};
use xynolog::errors::TransportError;
use xynolog::service_tables;
use xynolog::service_texts::{
    worker_messages_logged_limits_late_fields_engine,
    worker_messages_logged_limits_unlearned_fields_engine,
    worker_messages_logged_limits_unsent_fields_operation,
    worker_messages_logged_unreadable_fields_model,
    worker_messages_logged_unreadable_fields_stop_reason,
    worker_messages_logged_unreadable_fields_text_length,
};
use xynolog::types::{Engine, LogLevel, WorkerMessages};

use crate::error::{InferenceError, StructuredReadError};
use crate::limits_report::BUDGET;

/// A line of the log: its level, its message and its facts.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    level: LogLevel,
    message: &'static str,
    fields: Map<String, Value>,
}

impl Line {
    /// The line of the row named `name`, with `fields`.
    pub fn of<const N: usize>(name: &str, fields: [(&str, Value); N]) -> Line {
        static MESSAGES: LazyLock<WorkerMessages> = LazyLock::new(|| {
            service_tables::worker_messages()
                .expect("the SDK embeds Protocol's worker messages, which read as their type")
        });
        let row = MESSAGES
            .logged
            .iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("Protocol's worker messages state no line {name}"));
        Line {
            level: row.level,
            message: &row.message,
            fields: fields
                .into_iter()
                .map(|(field, fact)| (field.to_owned(), fact))
                .collect(),
        }
    }

    /// Write the line to the process's log.
    pub fn write(self) {
        xynolog_logging::log(self.level, self.message, Value::Object(self.fields));
    }
}

/// The answer `text` of `model`, asked for as an array, that could not be
/// read as one, for `failure`.
pub fn unreadable(model: &str, text: &str, failure: &StructuredReadError) -> Line {
    let length = text.chars().count().to_string();
    Line::of(
        "unreadable",
        [
            (
                "model",
                json!(worker_messages_logged_unreadable_fields_model(model)),
            ),
            (
                "textLength",
                json!(worker_messages_logged_unreadable_fields_text_length(
                    &length
                )),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_unreadable_fields_stop_reason(
                    &failure.stop_reason
                )),
            ),
            ("reason", json!(xynolog_logging::chain(failure))),
        ],
    )
}

/// `engine`, left out of a limits report because its limits could not be
/// learned, for `failure`.
pub(crate) fn limits_unlearned(engine: &Engine, failure: &InferenceError) -> Line {
    Line::of(
        "limits-unlearned",
        [
            (
                "engine",
                json!(worker_messages_logged_limits_unlearned_fields_engine(
                    engine.provider.as_str(),
                    &engine.model
                )),
            ),
            ("reason", json!(xynolog_logging::chain(failure))),
        ],
    )
}

/// `engine`, left out of a limits report because its limits were not
/// learned in time.
pub(crate) fn limits_late(engine: &Engine) -> Line {
    Line::of(
        "limits-late",
        [
            (
                "engine",
                json!(worker_messages_logged_limits_late_fields_engine(
                    engine.provider.as_str(),
                    &engine.model
                )),
            ),
            // The SDK has no text of this field: the row states the number itself.
            ("budgetMs", json!(BUDGET.as_millis().to_string())),
        ],
    )
}

/// The answer to a request on the channel `operation` that the bus did not
/// take, for `failure`.
pub(crate) fn limits_unsent(operation: &str, failure: &TransportError) -> Line {
    Line::of(
        "limits-unsent",
        [
            (
                "operation",
                json!(worker_messages_logged_limits_unsent_fields_operation(
                    operation
                )),
            ),
            ("error", json!(xynolog_logging::chain(failure))),
        ],
    )
}
