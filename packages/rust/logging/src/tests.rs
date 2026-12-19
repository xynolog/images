//! The line an event is written as, in each format; which events a level
//! writes; what a line carries of the request and the trace it was logged
//! in; and an error with its causes, as one line.
//!
//! What reaches stdout is not read here: `log` writes the line
//! `Logger::line` makes, and these tests read that line.

use super::{Logger, REQUEST_ID, chain, initialize};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use opentelemetry::Context;
use opentelemetry::trace::{SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState};
use serde_json::{Map, Value, json};
use std::error::Error;
use std::fmt;
use xynolog::service_texts::service_telemetry_log_lines_logger_simple;
use xynolog::types::{LogFormat, LogLevel};

/// Every level, the most severe first.
const LEVELS: [LogLevel; 5] = [
    LogLevel::Error,
    LogLevel::Warn,
    LogLevel::Info,
    LogLevel::Http,
    LogLevel::Debug,
];

/// How long a simple line's time is: `%Y-%m-%d %H:%M:%S`.
const SECONDS: usize = "2026-12-18 09:30:00".len();

fn logger(level: LogLevel, format: LogFormat) -> Logger {
    Logger { level, format }
}

/// The line `logger` writes for an event at a level it writes.
fn written(logger: &Logger, level: LogLevel, message: &str, fields: Value) -> String {
    logger
        .line(level, message, fields)
        .expect("the logger writes an event at its own level")
}

/// A JSON line's object, its members in the order the line writes them.
fn object(line: &str) -> Map<String, Value> {
    match serde_json::from_str(line).expect("a JSON line is JSON") {
        Value::Object(object) => object,
        other => panic!("a JSON line is one object, not {other}"),
    }
}

fn names(object: &Map<String, Value>) -> Vec<&str> {
    object.keys().map(String::as_str).collect()
}

/// A level as the protocol words it: its name in the configuration document.
fn word(level: LogLevel) -> String {
    match serde_json::to_value(level).expect("a level is a JSON string") {
        Value::String(word) => word,
        other => panic!("a level is a JSON string, not {other}"),
    }
}

/// The trace and the span a line is logged in, for the tests that log in one.
fn in_a_span() -> SpanContext {
    SpanContext::new(
        TraceId::from_hex("0af7651916cd43dd8448eb211c80319c").expect("a trace id"),
        SpanId::from_hex("b7ad6b7169203331").expect("a span id"),
        TraceFlags::SAMPLED,
        true,
        TraceState::default(),
    )
}

#[test]
fn as_json_an_event_is_one_object_its_level_its_message_its_fields_in_their_order_and_when_last() {
    let before = Timestamp::now();
    let line = written(
        &logger(LogLevel::Info, LogFormat::Json),
        LogLevel::Info,
        "Processing job",
        json!({"jobId": "job-1", "attempt": 2, "jobs": [{"jobType": "yield"}]}),
    );
    let after = Timestamp::now();

    let mut event = object(&line);
    assert_eq!(
        names(&event),
        ["level", "message", "jobId", "attempt", "jobs", "timestamp"]
    );
    let Some(Value::String(when)) = event.remove("timestamp") else {
        panic!("a JSON line says when as a string: {line}");
    };
    // When, in UTC, to the millisecond.
    let at: Timestamp = when.parse().expect("when is a timestamp");
    assert_eq!(format!("{at:.3}"), when);
    assert!(
        (before.as_millisecond()..=after.as_millisecond()).contains(&at.as_millisecond()),
        "{when} is between {before} and {after}"
    );
    assert_eq!(
        Value::Object(event),
        json!({
            "level": "info",
            "message": "Processing job",
            "jobId": "job-1",
            "attempt": 2,
            "jobs": [{"jobType": "yield"}],
        })
    );
}

#[test]
fn plainly_an_event_is_the_tables_logger_line_at_utc_to_the_second_and_its_fields_after_it_as_json()
{
    let before = Timestamp::now();
    let line = written(
        &logger(LogLevel::Info, LogFormat::Simple),
        LogLevel::Info,
        "Health endpoint ready",
        json!({"port": 24100, "address": "0.0.0.0"}),
    );
    let after = Timestamp::now();

    let when = &line[..SECONDS];
    let at = TimeZone::UTC
        .to_timestamp(
            DateTime::strptime("%Y-%m-%d %H:%M:%S", when).expect("a simple line starts with when"),
        )
        .expect("when is a time in UTC");
    assert!(
        (before.as_second()..=after.as_second()).contains(&at.as_second()),
        "{when} is between {before} and {after}"
    );
    assert_eq!(
        line,
        format!(
            "{} {}",
            service_telemetry_log_lines_logger_simple(when, "INFO", "Health endpoint ready"),
            r#"{"port":24100,"address":"0.0.0.0"}"#
        )
    );
}

#[test]
fn plainly_an_event_with_no_fields_has_nothing_after_its_message() {
    let simple = logger(LogLevel::Info, LogFormat::Simple);
    for fields in [Value::Null, json!({})] {
        let line = written(
            &simple,
            LogLevel::Warn,
            "Claim declined; parked until the next wake-up",
            fields,
        );
        assert_eq!(
            line,
            service_telemetry_log_lines_logger_simple(
                &line[..SECONDS],
                "WARN",
                "Claim declined; parked until the next wake-up"
            )
        );
    }
}

#[test]
fn an_event_is_one_line_though_its_message_and_its_fields_hold_line_ends() {
    let message = "Refused:\r\nline two\nline three\rline four";
    let fields = json!({"body": "one\r\ntwo"});

    let line = written(
        &logger(LogLevel::Info, LogFormat::Simple),
        LogLevel::Error,
        message,
        fields.clone(),
    );
    assert_eq!(
        line,
        format!(
            "{} {}",
            service_telemetry_log_lines_logger_simple(
                &line[..SECONDS],
                "ERROR",
                r"Refused:\r\nline two\nline three\rline four"
            ),
            r#"{"body":"one\r\ntwo"}"#
        )
    );

    let line = written(
        &logger(LogLevel::Info, LogFormat::Json),
        LogLevel::Error,
        message,
        fields.clone(),
    );
    assert!(!line.contains(['\r', '\n']), "{line:?}");
    let event = object(&line);
    assert_eq!(event["message"], message);
    assert_eq!(event["body"], fields["body"]);
}

#[test]
fn each_level_is_said_in_the_protocols_word_for_it_and_plainly_in_capitals() {
    for level in LEVELS {
        let line = written(
            &logger(LogLevel::Debug, LogFormat::Json),
            level,
            "said",
            Value::Null,
        );
        assert_eq!(object(&line)["level"], word(level), "{level:?}");

        let line = written(
            &logger(LogLevel::Debug, LogFormat::Simple),
            level,
            "said",
            Value::Null,
        );
        assert_eq!(
            line[SECONDS..],
            service_telemetry_log_lines_logger_simple("", &word(level).to_uppercase(), "said"),
            "{level:?}"
        );
    }
}

#[test]
fn the_documents_level_is_the_least_severe_event_written() {
    for (least, threshold) in LEVELS.into_iter().enumerate() {
        for format in [LogFormat::Json, LogFormat::Simple] {
            let logger = logger(threshold, format);
            let written: Vec<LogLevel> = LEVELS
                .into_iter()
                .filter(|&level| logger.line(level, "said", Value::Null).is_some())
                .collect();
            assert_eq!(written, LEVELS[..=least], "{threshold:?} as {format:?}");
        }
    }
}

#[test]
fn fields_that_are_no_object_are_the_events_detail_and_none_are_nothing() {
    let json = logger(LogLevel::Info, LogFormat::Json);
    let event = |fields: Value| {
        let mut event = object(&written(&json, LogLevel::Info, "Looked up", fields));
        event.remove("timestamp");
        Value::Object(event)
    };
    assert_eq!(
        event(Value::Null),
        json!({"level": "info", "message": "Looked up"})
    );
    assert_eq!(
        event(json!({})),
        json!({"level": "info", "message": "Looked up"})
    );
    for detail in [json!("not found"), json!([1, 2]), json!(3), json!(false)] {
        assert_eq!(
            event(detail.clone()),
            json!({"level": "info", "message": "Looked up", "detail": detail})
        );
    }
}

#[test]
fn an_event_logged_serving_a_request_in_a_span_carries_the_requests_id_then_the_trace_and_the_span()
{
    let _in_span = Context::current()
        .with_remote_span_context(in_a_span())
        .attach();

    let line = REQUEST_ID.sync_scope("req-1".to_owned(), || {
        written(
            &logger(LogLevel::Info, LogFormat::Json),
            LogLevel::Info,
            "Served",
            json!({"status": 200}),
        )
    });
    let event = object(&line);
    assert_eq!(
        names(&event),
        [
            "level",
            "message",
            "status",
            "requestId",
            "trace_id",
            "span_id",
            "timestamp"
        ]
    );
    assert_eq!(event["requestId"], "req-1");
    assert_eq!(event["trace_id"], "0af7651916cd43dd8448eb211c80319c");
    assert_eq!(event["span_id"], "b7ad6b7169203331");

    let line = REQUEST_ID.sync_scope("req-1".to_owned(), || {
        written(
            &logger(LogLevel::Info, LogFormat::Simple),
            LogLevel::Info,
            "Served",
            Value::Null,
        )
    });
    assert_eq!(
        line,
        format!(
            "{} {}",
            service_telemetry_log_lines_logger_simple(&line[..SECONDS], "INFO", "Served"),
            r#"{"requestId":"req-1","trace_id":"0af7651916cd43dd8448eb211c80319c","span_id":"b7ad6b7169203331"}"#
        )
    );
}

#[test]
fn an_event_logged_in_no_valid_span_carries_no_trace() {
    let _in_no_span = Context::current()
        .with_remote_span_context(SpanContext::empty_context())
        .attach();
    for format in [LogFormat::Json, LogFormat::Simple] {
        let line = written(
            &logger(LogLevel::Info, format),
            LogLevel::Info,
            "Outside",
            Value::Null,
        );
        assert!(!line.contains("trace_id"), "{line}");
        assert!(!line.contains("span_id"), "{line}");
    }
}

/// A failure that says its own words, caused by the next one.
#[derive(Debug)]
struct Failure {
    said: &'static str,
    cause: Option<Box<Failure>>,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.said)
    }
}

impl Error for Failure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause
            .as_deref()
            .map(|cause| cause as &(dyn Error + 'static))
    }
}

#[test]
fn chain_is_an_error_then_each_of_its_causes_in_turn_each_after_a_colon() {
    let alone = Failure {
        said: "the model answered nothing",
        cause: None,
    };
    assert_eq!(chain(&alone), "the model answered nothing");

    let caused = Failure {
        said: "the job failed",
        cause: Some(Box::new(Failure {
            said: "the request was refused",
            cause: Some(Box::new(Failure {
                said: "connection reset",
                cause: None,
            })),
        })),
    };
    assert_eq!(
        chain(&caused),
        "the job failed: the request was refused: connection reset"
    );
}

#[test]
#[should_panic(expected = "the logger is initialized once")]
fn the_logger_is_initialized_once() {
    initialize(LogLevel::Error, LogFormat::Json);
    initialize(LogLevel::Error, LogFormat::Json);
}
