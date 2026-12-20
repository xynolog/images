//! Log lines on stdout, at the level and in the format the configuration
//! document names (`logLevel`, `logFormat`): `json`, one object per line
//! carrying the active trace's `trace_id` and `span_id`; `simple`,
//! `<timestamp> [<LEVEL>] <message>` followed by any fields as JSON. Either
//! is one line: a line end inside a message is written as the two characters
//! `\n` or `\r`.

#![forbid(unsafe_code)]

use opentelemetry::trace::TraceContextExt;
use serde_json::{Map, Value, json};
use std::io::Write;
use std::sync::OnceLock;
use xynolog::service_texts::service_telemetry_log_lines_logger_simple;
use xynolog::types::{LogFormat, LogLevel};

struct Logger {
    level: LogLevel,
    format: LogFormat,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

tokio::task_local! {
    /// The request a line is logged for, when it is logged while serving one.
    pub static REQUEST_ID: String;
}

pub fn initialize(level: LogLevel, format: LogFormat) {
    if LOGGER.set(Logger { level, format }).is_err() {
        panic!("the logger is initialized once");
    }
}

pub fn error(message: &str, fields: Value) {
    log(LogLevel::Error, message, fields);
}
pub fn warn(message: &str, fields: Value) {
    log(LogLevel::Warn, message, fields);
}
pub fn info(message: &str, fields: Value) {
    log(LogLevel::Info, message, fields);
}
pub fn debug(message: &str, fields: Value) {
    log(LogLevel::Debug, message, fields);
}

pub fn log(level: LogLevel, message: &str, fields: Value) {
    let Some(logger) = LOGGER.get() else { return };
    let Some(line) = logger.line(level, message, fields) else {
        return;
    };
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
}

impl Logger {
    /// The line an event is written as, in this logger's format; none for an
    /// event less severe than its level.
    fn line(&self, level: LogLevel, message: &str, fields: Value) -> Option<String> {
        if level > self.level {
            return None;
        }
        let mut meta: Map<String, Value> = match fields {
            Value::Object(map) => map,
            Value::Null => Map::new(),
            other => Map::from_iter([("detail".to_owned(), other)]),
        };
        if let Ok(request_id) = REQUEST_ID.try_with(Clone::clone) {
            meta.insert("requestId".to_owned(), json!(request_id));
        }
        let context = opentelemetry::Context::current();
        let span = context.span();
        let span_context = span.span_context();
        if span_context.is_valid() {
            meta.insert(
                "trace_id".to_owned(),
                json!(span_context.trace_id().to_string()),
            );
            meta.insert(
                "span_id".to_owned(),
                json!(span_context.span_id().to_string()),
            );
        }
        let now = jiff::Timestamp::now();
        let line = match self.format {
            LogFormat::Json => {
                let mut object = Map::new();
                object.insert("level".to_owned(), json!(level.as_str()));
                object.insert("message".to_owned(), json!(message));
                object.extend(meta);
                object.insert("timestamp".to_owned(), json!(format!("{now:.3}")));
                Value::Object(object).to_string()
            }
            LogFormat::Simple => {
                let fields = if meta.is_empty() {
                    String::new()
                } else {
                    format!(" {}", Value::Object(meta))
                };
                let line = service_telemetry_log_lines_logger_simple(
                    &now.strftime("%Y-%m-%d %H:%M:%S").to_string(),
                    &level.as_str().to_uppercase(),
                    &message.replace('\r', r"\r").replace('\n', r"\n"),
                );
                format!("{line}{fields}")
            }
        };
        Some(line)
    }
}

/// A line of the log, as a value: its level, its message and its facts. A
/// service whose reader relies on a line builds it as one, so that a test
/// holds it to the words Protocol states.
#[derive(Debug, Clone, PartialEq)]
#[must_use = "a line is logged by `write`"]
pub struct Line {
    pub level: LogLevel,
    pub message: String,
    pub fields: Map<String, Value>,
}

impl Line {
    /// Write the line to the process's log.
    pub fn write(&self) {
        log(
            self.level,
            &self.message,
            Value::Object(self.fields.clone()),
        );
    }
}

/// An error and the errors that caused it, as one line.
pub fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(feature = "testing")]
pub mod testing;

#[cfg(test)]
mod tests;
