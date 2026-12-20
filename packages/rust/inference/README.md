# xynolog-inference

What a Xynolog service asks of a model, with no provider in it.

**Not published.** It is a crate of this workspace. A service's logic names
what is here alone. The drivers that implement `InferenceClient` are
`xynolog-inference-drivers`, which only a service's binary depends on. `scripts/check-dependency-boundaries.sh` holds
that this crate links no HTTP crate, no NATS crate, and no drivers.

| Module | What it holds |
|---|---|
| `client` | `InferenceClient`, the client every driver is, and what it answers: a text, a structured generation's elements, the tokens a call cost, a model's `Limits`, and whether the model holds a reply to a schema, which a service can ask at its start. A service's tests implement it too, where the factory's clients go. |
| `error` | How a call fails: the four failures Protocol's `worker/failure-class-cases.json` names of a driver, each in the words of `worker/messages.json`; and the three with no status: a request that went unanswered, which keeps what ended it as its source, limits a provider did not state, and a generation over its model's window, which is not asked for. |
| `structured` | A reply read as the JSON array it was asked for, and the failure of one that is not. |
| `schema` | `array_schema`: an element schema rewritten into one of the three `Dialect`s providers take one in, as what is sent for an array of such elements, and the provider's answer read back so that an element is the same whichever provider wrote it. A schema it does not know how to rewrite is refused, by the keyword and where it is. |
| `tokens` | The tokens a provider says a generation cost, read from its reply under its own names, and answered as a usage only where it counted both. |
| `estimate` | Whether a prompt, at `xynolog-text`'s estimate of its tokens, and its budget fit a model's window, for a driver whose server does not refuse what does not fit. |
| `catalogue` | `read_catalogue`: what models.dev says of each model of Google, OpenAI and Together, whose APIs do not say it, from the file at the path it is given. It is strict: a member missing, one it does not know, or a word it does not know of a fact it answers is refused. The members no caller reads are held to be there and to nothing more. |
| `once` | `Once`, what a driver learns once for every caller: shared by the callers that ask at once, ended by none of them, and not kept when it fails. |
| `limits_report` | `answer_limits_requests`: a service's answer to the bus's requests for its models' limits, on the `{Job,Gather,Match}LimitsRequested` operations. |
| `said` | The lines logged of a model asked something, each at the level and in the message its row of Protocol's `worker/messages.json` states under `logged`: the limits report's, and the one every driver says of a reply that could not be read. A driver builds its own provider's with `line`, as an `xynolog_logging::Line`. |
| `telemetry` | `Generation`, the counts of each generation: the `xynolog.inference.*` rows of Protocol's `service-telemetry/telemetry.json`, on the meter of whatever provider the process installed. |

## The model catalogue

`catalogue/` holds the one catalogue file the repository keeps,
`model-catalogue.json`, its licence notice, and the script that makes both
from the npm package `package.json` pins there. The Worker's and the
Librarian's images carry the file at
`/usr/share/xynolog/model-catalogue.json`, and `tests/catalogue.rs` reads it.
The crate embeds no copy and looks in no place of its own.

A bump of the pin comes with the file made again, or CI's `model-catalogue`
job fails:

```bash
cd packages/rust/inference/catalogue
npm ci --ignore-scripts
npm run generate:model-catalogue
```

## Tests

The tests run Protocol's tables where they state what is here:
`tests/failures.rs` the failure-class table's names and members,
`tests/limits_report.rs` the bus's `LIMITS_OPERATIONS` and the `limits-*`
lines of `worker/messages.json`,
`tests/estimate.rs` the estimated tokens of `text/chunk-cases.json`, and
`tests/telemetry.rs` the telemetry table's inference rows.

`tests/schema.rs` runs `tests/schema-cases.json`, which states what the
rewriting does, case by case. Python's `xynolog_inference` runs the same
table while it stands, and the element schemas of a detection in it are held
to Protocol's `worker/answer-formats.json`.

`tests/python_census.rs` holds the order of the reasoning efforts equal to
Python's, while both stand.
