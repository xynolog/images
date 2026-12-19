//! The lines a driver logs: the rows of Protocol's `worker/messages` that
//! are drivers' (WORKER-SERVICE.md O2).
//!
//! Each line is at the level and in the message its row states. Its facts
//! are the row's fields, each in the form the SDK's text of it gives, and
//! the facts the row carries beside them.

use serde_json::{Map, Value, json};
use xynolog::service_tables::worker_messages;
use xynolog::service_texts::{
    worker_messages_logged_unreadable_fields_model,
    worker_messages_logged_unreadable_fields_stop_reason,
    worker_messages_logged_unreadable_fields_text_length,
};
use xynolog::types::LogLevel;
use xynolog_inference::error::StructuredReadError;

/// A line of the log: its level, its message and its facts.
pub(crate) struct Line {
    level: LogLevel,
    message: String,
    facts: Map<String, Value>,
}

impl Line {
    /// The line of the row named `name`, with `facts`.
    pub(crate) fn of<const N: usize>(name: &str, facts: [(&str, Value); N]) -> Line {
        let messages = worker_messages().expect("the SDK holds the table of what a Worker says");
        let row = messages
            .logged
            .into_iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("the table of what a Worker logs has no {name} row"));
        Line {
            level: row.level,
            message: row.message,
            facts: facts
                .into_iter()
                .map(|(fact, value)| (fact.to_owned(), value))
                .collect(),
        }
    }

    /// Write the line to the process's log.
    pub(crate) fn write(self) {
        xynolog_logging::log(self.level, &self.message, Value::Object(self.facts));
    }
}

/// How long `text` is, in code points, in decimal digits.
pub(crate) fn length(text: &str) -> String {
    text.chars().count().to_string()
}

/// An answer `model` gave as `text` that is not the array it was asked for,
/// as `unread` says.
pub(crate) fn unreadable(model: &str, text: &str, unread: &StructuredReadError) -> Line {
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
                    &length(text)
                )),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_unreadable_fields_stop_reason(
                    &unread.stop_reason
                )),
            ),
            ("reason", json!(xynolog_logging::chain(unread))),
        ],
    )
}
