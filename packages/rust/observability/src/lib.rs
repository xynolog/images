//! Xynolog's observability: the telemetry a process exports over OTLP/HTTP —
//! its spans, its metrics, the instruments every process shares and the
//! readings it takes of itself. The bus log's trace field is read from here
//! (`xynolog::bus_log`). Its log lines are `xynolog-logging`'s.

#![forbid(unsafe_code)]

pub mod alloc;
pub mod telemetry;
