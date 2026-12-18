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
| `factory` | none | `create_inference_client`: the client of the provider an `Engine` names, at the address and with the key and catalogue a service's document states beside it, as an `InferenceDriver`, the one type of every provider's client. A provider that always takes a key, as Protocol's provider-keys table says, is refused without one first (`KeyRequired`); a provider it makes no client of is refused by its name (`NotMade`), and so is one whose feature, of the provider's name, this build was made without (`FeatureOff`). Each refusal is in the words of Protocol's `factory` row. It makes no provider's client yet. |
| `mock` | none | `MockInferenceClient`: answers from the `Replies` it is given, in order, the last given again, each with its stop reason; answers the limits it was given; keeps every call made of it, and none dropped while it waits; reads a structured reply as a driver does. It says it is Ollama's `mock-model`. |
| `requests` | `ollama` or `anthropic` | The client a driver sends its requests with, which follows no redirect and reads no proxy from the environment; and `answered`, asking again for a request its provider refused or left unanswered, as the driver's own `Again` says: the least wait before each asking, and a wait the refusal states waited in its place up to the longest the driver waits. |

Each provider's driver is behind a feature of its name, `ollama` and
`anthropic`, both on by default.

The tests run Protocol's vocabulary where it decides what is here:
`tests/factory.rs` asks for a client of each provider `InferenceProvider`'s
schema names, with a key and without, as Protocol's provider-keys table says
each takes one.
