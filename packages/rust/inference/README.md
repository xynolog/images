# xynolog-inference

What a Xynolog service asks of a model, with no provider in it.

**Not published.** It is a crate of this workspace. A service's logic names
what is here alone. The drivers that implement `InferenceClient` are
`xynolog-inference-drivers`, which only a service's binary depends on. `scripts/check-dependency-boundaries.sh` holds
that this crate links no HTTP crate, no NATS crate, and no drivers.

| Module | What it holds |
|---|---|
| `client` | `InferenceClient`, the client every driver is, and what it answers: a text, a structured generation's elements, the tokens a call cost, and a model's `Limits`. A service's tests implement it too, where the factory's clients go. |
| `error` | How a call fails: the four failures Protocol's `worker/failure-class-cases.json` names of a driver, each in the words of `worker/messages.json`; and the three with no status: a request that went unanswered, which keeps what ended it as its source, limits a provider did not state, and a generation over its model's window, which is not asked for. |
| `structured` | A reply read as the JSON array it was asked for, and the failure of one that is not. |
| `tokens` | The tokens a provider says a generation cost, read from its reply under its own names, and answered as a usage only where it counted both. |
| `estimate` | Whether a prompt, at `xynolog-text`'s estimate of its tokens, and its budget fit a model's window, for a driver whose server does not refuse what does not fit. |
| `once` | `Once`, what a driver learns once for every caller: shared by the callers that ask at once, ended by none of them, and not kept when it fails. |
| `limits_report` | `answer_limits_requests`: a service's answer to the bus's requests for its models' limits, on the `{Job,Gather,Match}LimitsRequested` operations. |
| `said` | The lines logged of a model asked something, each at the level and in the message its row of Protocol's `worker/messages.json` states under `logged`: the limits report's, and the one every driver says of a reply that could not be read. A driver builds its own provider's with `line`, as an `xynolog_logging::Line`. |
| `telemetry` | `Generation`, the counts of each generation: the `xynolog.inference.*` rows of Protocol's `service-telemetry/telemetry.json`, on the meter of whatever provider the process installed. |

The tests run Protocol's tables where they state what is here:
`tests/failures.rs` the failure-class table's names and members,
`tests/limits_report.rs` the bus's `LIMITS_OPERATIONS` and the `limits-*`
lines of `worker/messages.json`,
`tests/estimate.rs` the estimated tokens of `text/chunk-cases.json`, and
`tests/telemetry.rs` the telemetry table's inference rows.
