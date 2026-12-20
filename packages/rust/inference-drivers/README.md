# xynolog-inference-drivers

The implementations of `xynolog-inference`'s `InferenceClient`, and the
factory that makes the client of the provider an engine names.

**Not published.** It is a crate of this workspace. Only a service's binary
depends on it: a service's logic names `xynolog-inference`'s trait alone,
and its tests reach the mock as a dev-dependency.
`scripts/check-dependency-boundaries.sh` holds that no crate of the
workspace links it, that it reaches reqwest through its providers' features,
and that with none of them it reaches no HTTP crate.

| Module | Feature | What it holds |
|---|---|---|
| `factory` | none | `create_inference_client`: the client of the provider an `Engine` names, at the address and with the key and catalogue a service's document states beside it, as an `InferenceDriver`, the one type of every provider's client. A provider that always takes a key, as Protocol's provider-keys table says, is refused without one first (`KeyRequired`); a provider it makes no client of is refused by its name (`NotMade`), and so is one whose feature, of the provider's name, this build was made without (`FeatureOff`). A provider whose API does not say how a model is asked is made a client with what the model catalogue says of it, and refused where the catalogue cannot be read, does not list the model, or names a least effort the provider's API has no level for (`CatalogueRequired`); no other provider has the catalogue read. Each of these refusals is in the words of Protocol's `factory` row. A process that can make no client to send a provider's requests with, for want of a crypto provider or of certificates to trust, is refused one (`Unready`), with the cause as its source. It makes the clients of Anthropic, Google, Ollama and OpenAI: every other provider is refused. |
| `anthropic` | `anthropic` | `AnthropicInferenceClient`: a Claude model, asked over Anthropic's HTTP API as Protocol's `WORKER-SERVICE.md` states each request. Its limits are the Models API's two ceilings, learned once for every caller (M3, M5), and an array is asked only of a model the Models API says holds a reply to a schema (F13). A generation is one message, with no temperature (D20), asked for as a stream above 21,333 tokens (Y9) and read the same. A request refused for now or left unanswered is asked three times in all (F10), after the wait the refusal states, up to two minutes (F11). An answer the provider withheld is a failure (F12). It logs the `anthropic-*`, `withheld` and `unreadable` rows of `worker/messages` (O2). |
| `google` | `google` | `GoogleInferenceClient`: a Gemini model, asked over Google's Gemini Developer API as Protocol's `WORKER-SERVICE.md` states each request. Its limits are `models.get`'s two ceilings, learned once for every caller (M3, M6), and a generation does not wait for them. Whether the model holds a reply to a schema, whether it takes a temperature and how its thinking is set is the model catalogue's word, which it is made with: an array is asked only of a model the catalogue says holds a reply to a schema, and each request asks for the least thinking the catalogue allows. A generation is one `generateContent`, answered whole, which nothing is to be kept of, and lasts as long as its caller waits. A request is asked again as Anthropic's is (F10), after the wait the refusal states in a header or in its body. An answer or a prompt the provider withheld is a failure (F12), and so is more than one answer. It logs the `google-*`, `withheld`, `several` and `unreadable` rows of `worker/messages` (O2). |
| `ollama` | `ollama` | `OllamaInferenceClient`: a model served by an Ollama, asked over its HTTP API as Protocol's `WORKER-SERVICE.md` states each request. Its limits are the model's one window, which `/api/show` states, learned once for every caller (M2, M3). A generation is one `/api/generate`, answered whole (D1), with its window stated and sized to the prompt and the answer (D3). A prompt and budget over the model's window are refused, and nothing is asked. No request is asked again, and a generation lasts as long as its caller waits: a caller that drops it closes its connection. Each request is sent on a connection of its own. It logs the `ollama-*` and `unreadable` rows of `worker/messages` (O2). |
| `openai` | `openai` | `OpenAiInferenceClient`: a model of OpenAI's, asked over its Responses API as Protocol's `WORKER-SERVICE.md` states each request (D24). The API states nothing of a model, so its limits too are the model catalogue's word, which it is made with, and it is asked for none (M7): an array is asked only of a model the catalogue says holds a reply to a schema, each request asks for the least effort the catalogue names, and a temperature is sent only where that effort is none or nothing sets one. A generation is one `POST /responses`, answered whole, which the provider is told not to store, and lasts as long as its caller waits. A request is asked again as Anthropic's is (F10), after the wait a header of the refusal states. An answer is the one text of the model's final message (D27). One the provider withheld is a failure (F12), and so are a generation the provider says failed and more than one text. It logs the `openai-empty`, `generation-failed`, `withheld`, `several` and `unreadable` rows of `worker/messages` (O2). |
| `together` | `together` | `TogetherInferenceClient`: a model Together serves, asked over its Chat Completions API as Protocol's `WORKER-SERVICE.md` states each request (D25). The API states a model's window alone, in its one list of every model, learned once for every caller (M3, M8), and a generation does not wait for it. The most the model writes is the model catalogue's word, which the client is made with, and so is its window where the list leaves that out, which is logged; a model the list does not have has no limits. An array is asked only of a model the catalogue says holds a reply to a schema, a temperature is sent only where it says the model takes one, and thinking that can be turned off is, with the least effort it names asked for otherwise. A generation is one `POST /chat/completions`, answered whole, and lasts as long as its caller waits. A request is asked again as Anthropic's is (F10), after the wait a header of the refusal states. An answer is its one choice's content (D27), and more than one choice is a failure. Together has no word for an answer withheld, and keeps what it is sent unless the key's organisation is set otherwise, which no request can ask. It logs the `together-*`, `several` and `unreadable` rows of `worker/messages` (O2). |
| `mock` | none | `MockInferenceClient`: answers from the `Replies` it is given, in order, the last given again, each with its stop reason; answers the limits it was given; keeps every call made of it, and none dropped while it waits; reads a structured reply as a driver does. It says it is Ollama's `mock-model`. |
| `requests` | any provider's | The client a driver sends its requests with, which follows no redirect and reads no proxy from the environment, and keeps its connections for the next request or closes each, as its driver says; and `answered`, asking again for a request its provider refused or left unanswered, as the driver's own `Again` says: the least wait before each asking, and a wait the refusal states, in a header or in its body, waited in its place up to the longest the driver waits. |
| `hosted` | `anthropic`, `google`, `openai` or `together` | Private: what the driver of a hosted provider, one asked over the internet with a key, does as every other's does. The one policy a request is asked again by (F10, F11), the words a refusal and a request left unanswered fail in (F3, F14), and what is made, counted and logged of what a generation was answered with (O2, T3). A driver states its requests and reads its answers. |

Each provider's driver is behind a feature of its name, `anthropic`, `google`,
`ollama`, `openai` and `together`, all on by default.

The tests run Protocol's vocabulary where it decides what is here:
`tests/factory.rs` asks for a client of each provider `InferenceProvider`'s
schema names, with a key and without, as Protocol's provider-keys table says
each takes one. `tests/anthropic` runs the driver against an Anthropic API it
plays over HTTP, each request `worker/prompt-cases` states of an Anthropic
engine among them, and `tests/anthropic_logged` reads the lines the driver
writes to its process's log, against `worker/messages`. `tests/driver_cases`
runs Protocol's `inference/driver-cases` against every driver: all that it
states of Google's, OpenAI's and Together's, and how a request of the others is
asked again and how a generation of theirs is counted. Of those three it holds
too what the table does not state and is so of each: how long a generation
lasts and on what connection, what a key no request can carry fails as, and
what callers share of a discovery. `tests/google`, `tests/openai` and
`tests/together`, and the `_logged` beside each, hold what is so of one alone:
answers the table has none of, the values its lines carry, and how each of its
models is asked that the catalogue in an image lists. `tests/ollama` runs the
driver against an Ollama it plays over HTTP: each request
`worker/prompt-cases` states of an Ollama, the lines it logs against
`worker/messages`, and what it counts against `service-telemetry/telemetry`.
`tests/unready.rs` asks for a client where none can be made, and
`tests/unreached.rs` asks a provider that takes no connection.
`src/python_census.rs` holds the numbers the Ollama driver restates from
Python's `xynolog_inference` equal to Python's, while both stand.

The live leg, `examples/ollama_live.rs`, holds the Ollama driver against a real
Ollama, to what only one shows: its `/api/show`, its hold on an answer's
schema, its token counts and stop reasons, and its refusal of a model it does
not hold. It judges no word the model says, pulls no model and changes none.
`make test-ollama-live` runs it against an Ollama of the run's own, the image
and the model the launcher runs, and CI's `ollama-live` job runs that. Against
an Ollama of your own that holds the model:

```sh
cargo run --example ollama_live -- http://127.0.0.1:11434 gemma3:270m
```
