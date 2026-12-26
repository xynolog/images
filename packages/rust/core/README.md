# xynolog-core

[![codecov](https://codecov.io/gh/xynolog/images/graph/badge.svg?component=rust-core)](https://app.codecov.io/gh/xynolog/images/components)

What Xynolog's Rust services share and no client needs.

**Not published.** It is a crate of this workspace, built into the
[gateway](../../../gateway/README.md), the
[dispatcher](../../../dispatcher/README.md), the
[Archivist](../../../archivist/README.md) and the
[Smelter](../../../smelter/README.md). To use Xynolog from Rust, the
crate you want is [`xynolog`](https://github.com/xynolog/sdk/tree/main/rust/sdk).

| Module | What it holds |
|---|---|
| `spec` | The spec each service is built against, embedded when it compiles from the texts the SDK holds (`xynolog::schema_texts`): validators for every component schema, each bus channel's facts as the SDK states them (`xynolog::channels::CHANNEL_FACTS`), the most bytes a frame sent on the bus may be, and the route-table comparison. |
| `config` | Reading a configuration document from `--config`, validated against its schema before it is used, into its type, which is the SDK's (`xynolog::types`). |
| `naming` | Giving every principal a reply mentions, a person or an agent, the name its profile states, as Protocol's `principals/naming-cases.json` says. |
| `streams` | The streams of the event log, each by its name as Protocol's `archivist/layout.json` gives it, and which of them a recorded event is in, as `bus/registry.json` says. |
| `nats` (feature `nats`) | Reaching the messaging broker. Only a crate that implements a broker-backed interface enables it, and CI holds the crates that must not. |

It is separate from the SDK so that a client links none of this: no
validators, no configuration reader, no broker.

A protocol type it reaches is the SDK's (`xynolog::types`): one home for
each. The lines it logs are
[`xynolog-logging`](../logging/README.md)'s, and how it
reaches the bus is the SDK's client over
[`xynolog-http-transport`](https://github.com/xynolog/sdk/tree/main/rust/http-transport).
