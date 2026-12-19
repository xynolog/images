# xynolog-vectors-drivers

The implementations of [`xynolog-vectors`](../vectors/README.md)' traits,
and the factory that makes the one a service's configuration names.

**Not published.** It is a crate of this workspace. A service's binary is
its only crate that depends on this one. Each vendor's driver is behind a
feature of the vendor's name, all on by default. A configuration that names
a driver whose feature is off is refused with the feature's name.

| Module | Feature | What it is |
|---|---|---|
| `memory` | none | The index in the process's memory, held to the same contract as the Qdrant's: for tests, and for no deployment |
| `mock` | none | An embedding provider that asks nobody: for tests |
| `qdrant` | `qdrant` | The index in a Qdrant, over its HTTP API, presenting a token in `api-key`: a store, and a reader, which makes nothing and needs a token that only reads |
| `ollama` | `ollama` | The embedding provider Ollama, over its HTTP API |
| `voyage` | `voyage` | The embedding provider Voyage, over its HTTP API |
| `factory` | none | The store and the reader of a `VectorsConfig`, each connected as it is made, and the provider of an `EmbeddingConfig`. A reader has the reads and no write, and hands out nothing that writes |

How a provider is asked for many texts (the texts in a request, the
requests at once, a request's time, a busy provider asked again) is
Protocol's `embedding/requests.json`, and every provider driver asks
through one place that reads it.

## Tests

- `tests/memory.rs` runs the store contract (`tests/store_contract/`) over
  Protocol's `vectors/store-cases.json` and the stored parts of
  `vectors/payload-cases.json` against the memory store.
- `tests/qdrant.rs` holds what the Qdrant store and reader ask of a Qdrant
  against a stand-in: the collections `vectors/token-cases.json` names, the
  collections and points the payload table states, the token, and that a
  reader makes nothing.
- `tests/providers.rs` holds both providers to the embedding-requests table
  against a stand-in that plays either.
- `tests/factory.rs` has one case for each kind of configuration, and for
  each kind whose feature is off. CI also runs the tests with no vendor
  feature on.

The values the drivers share with the Librarian's Qdrant reader and its
providers in [`shared/python/vectors`](../../../shared/python/vectors/README.md),
which no table of Protocol owns (the Qdrant client's times, its page of
vectors and its searches at once, and the providers' time to connect), are
held to the Python's by a census (`src/python_census.rs`) that reads them
from the Python source. It goes when the Python does.

The live leg holds the Qdrant store, and a reader with the Librarian's
token, against a real Qdrant, one run with an API key and its JWT access
control on. It deletes every collection of that Qdrant.
`make test-qdrant-live` runs it against a Qdrant of the run's own, the image the
launcher runs, and CI's `qdrant-live` job runs that. Against a Qdrant of
your own:

```sh
printf '%s\n' "$key" | cargo run --example qdrant_live -- 127.0.0.1 6333
```
