# xynolog-observability

[![codecov](https://codecov.io/gh/xynolog/images/graph/badge.svg?component=rust-observability)](https://app.codecov.io/gh/xynolog/images/components)

What a Xynolog service writes about itself, and what exports it.

**Not published.** It is a crate of this workspace, built into the
[gateway](../../../gateway/README.md), the
[dispatcher](../../../dispatcher/README.md) and the
[Archivist](../../../archivist/README.md). An application built on the
SDK installs an OpenTelemetry of its own instead:
[`xynolog-telemetry`](https://github.com/xynolog/sdk/tree/main/rust/telemetry) says how.

| Module | What it holds |
|---|---|
| `telemetry` | Spans and metrics over OTLP/HTTP, configured from the environment the process reads itself, under a resource naming the service, its version and the knowledge base it serves (`xynolog.kb`, its DID), and registered as the process's OpenTelemetry: what `xynolog-telemetry`'s spans, the transport's among them, report to. With it, the count of the emits a gateway accepted (`xynolog.bus.emit`); the meter a service makes its own instruments on; the readings a process takes of itself (start time, restarts under a supervisor, runtime lag, memory) and of a fatal panic; and the memory resident now (`resident_bytes`), which a service may write beside a line of its log. It gives the bus log its trace (`xynolog::bus_log`). |
| `logging` | Log lines on stdout, at the level and in the format a configuration document names; each line at a level of its own (`error`, `warn`, `info`, `debug`), or at one a table states (`log`). |
| `alloc` | The allocator's own count of memory in use. |

It is separate from `xynolog-telemetry` so that a client links no exporter
and no OpenTelemetry SDK, which CI holds of the transport.
