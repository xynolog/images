# xynolog-logging

A Xynolog service's log lines.

**Not published.** It is a crate of this workspace, built into the
[gateway](../../../gateway/README.md), the
[dispatcher](../../../dispatcher/README.md), the
[Archivist](../../../archivist/README.md) and the
[Smelter](../../../smelter/README.md).

Each line is written on stdout, at the level and in the format the
service's configuration document names (`logLevel`, `logFormat`):

- `json`: one object a line, of the event's `level` and `message`, its
  fields, the `requestId` of the request it was logged serving, the
  `trace_id` and `span_id` of the trace it was logged in, and last its
  `timestamp`, in UTC to the millisecond.
- `simple`: the `logger` row's `simple` line of Protocol's
  service-telemetry log-lines table, `<timestamp> [<LEVEL>] <message>`, in
  UTC to the second, then the event's fields as JSON when it has any. A line
  end inside the message is written as the two characters `\n` or `\r`, so
  an event is one line.

An event is logged at a level of its own (`error`, `warn`, `info`,
`debug`), or at one a table states (`log`). `Line` is a line as a value, its
level, its message and its fields, which a test can hold to the row of
Protocol's that states it before it is written. `chain` is an error and the
errors that caused it, as one line.

With the `testing` feature, `testing` is how a crate's tests read what they
log: `logged_by` runs one test again in a process of its own and reads its
lines, and `line_of` is the line a row of Protocol's messages states.

It links no network crate: no HTTP crate, no NATS crate and no OTLP
exporter, which `scripts/check-dependency-boundaries.sh` holds. A crate
that may link none of those logs through it. The telemetry a process
exports is [`xynolog-observability`](../observability/README.md)'s.
