//! Log lines on stdout. A stub: the logger moves here from
//! `xynolog-observability`.

#![forbid(unsafe_code)]

use serde_json::Value;
use xynolog::types::{LogFormat, LogLevel};

struct Logger {
    level: LogLevel,
    format: LogFormat,
}

tokio::task_local! {
    /// The request a line is logged for, when it is logged while serving one.
    pub static REQUEST_ID: String;
}

pub fn initialize(level: LogLevel, format: LogFormat) {
    todo!("{level:?} {format:?}")
}

pub fn error(message: &str, fields: Value) {
    todo!("{message} {fields}")
}
pub fn warn(message: &str, fields: Value) {
    todo!("{message} {fields}")
}
pub fn info(message: &str, fields: Value) {
    todo!("{message} {fields}")
}
pub fn debug(message: &str, fields: Value) {
    todo!("{message} {fields}")
}

pub fn log(level: LogLevel, message: &str, fields: Value) {
    todo!("{level:?} {message} {fields}")
}

impl Logger {
    fn line(&self, level: LogLevel, message: &str, fields: Value) -> Option<String> {
        todo!(
            "{:?} {:?} {level:?} {message} {fields}",
            self.level,
            self.format
        )
    }
}

pub fn chain(error: &dyn std::error::Error) -> String {
    todo!("{error}")
}

#[cfg(test)]
mod tests;
