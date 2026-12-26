# Rust

The first three are the Rust SDK's crates, which live in the [SDK repository](https://github.com/xynolog/sdk/tree/main/rust); the services build against them from the SDK artifact bundle. The rest are this workspace's, and are built into the binaries of the services in [images/](../../README.md): what the services share, and what one service alone uses. Six crates that one service alone uses are still beside its binary: [archivist/record](../../archivist/record), [archivist/staging](../../archivist/staging), [librarian/answers](../../librarian/answers/README.md), [smelter/follow](../../smelter/follow), [weaver/follow](../../weaver/follow) and [worker/jobs](../../worker/jobs).

| Crate | Published | What it is |
|---|---|---|
| [xynolog](https://github.com/xynolog/sdk/tree/main/rust/sdk) | [![crates.io](https://img.shields.io/crates/v/xynolog.svg)](https://crates.io/crates/xynolog) | The Rust SDK: the client of a knowledge base, the protocol's types, sessions and state units |
| [xynolog-http-transport](https://github.com/xynolog/sdk/tree/main/rust/http-transport) | [![crates.io](https://img.shields.io/crates/v/xynolog-http-transport.svg)](https://crates.io/crates/xynolog-http-transport) | The SDK's transport over a gateway, and signing a person or a service in |
| [xynolog-telemetry](https://github.com/xynolog/sdk/tree/main/rust/telemetry) | [![crates.io](https://img.shields.io/crates/v/xynolog-telemetry.svg)](https://crates.io/crates/xynolog-telemetry) | The SDK's spans and counts, reported to whatever OpenTelemetry the application installed. It exports nothing |
| [xynolog-bolt](./bolt/README.md) | Not published | Neo4j's Bolt protocol, as a graph store speaks it: a connection over TCP, plain or TLS, the handshake, PackStream, a statement and a transaction, and a bounded pool of connections. The client is the workspace's own |
| [xynolog-core](./core/README.md) | Not published | What the Rust services share and no client needs: the embedded spec and its validators, the configuration documents, how the principals a reply mentions are named, the reach to the messaging broker |
| [xynolog-dispatcher-handlers](./dispatcher-handlers/README.md) | Not published | What the dispatcher answers, and the job queue it keeps jobs in, as a contract with no broker in it |
| [xynolog-dispatcher-jetstream](./dispatcher-jetstream/README.md) | Not published | The dispatcher's job queue on NATS JetStream, behind that contract |
| [xynolog-graph](./graph/README.md) | Not published | What a service asks of the graph, with no graph server in it: the reader and the store, what a node holds, the schema's names, the database a knowledge base's graph is in, and how a listing is ordered |
| [xynolog-graph-drivers](./graph-drivers/README.md) | Not published | The implementations of the graph's traits: the graph in memory, and the factory that makes the store or the reader a configuration names, a reader having no write |
| [xynolog-http-service](./http-service/README.md) | Not published | What the Rust services that serve HTTP share: connections a service can close from its side, the bearer credential, and the verifier of tokens from the trusted issuer |
| [xynolog-inference](./inference/README.md) | Not published | What a service asks of a model, with no provider in it: the client trait, what it answers and how it fails, reading a reply, the discovery a driver's callers share, the answer to the bus's limits requests, and the counts of each generation |
| [xynolog-inference-drivers](./inference-drivers/README.md) | Not published | The mock, the requests every provider's driver asks through, each provider behind a feature of its name, and the factory that makes the client an engine names |
| [xynolog-logging](./logging/README.md) | Not published | A Rust service's log lines, on stdout, at the level and in the format its configuration document names. It links no network crate |
| [xynolog-observability](./observability/README.md) | Not published | What a Rust service reports about itself: telemetry exported over OTLP, and the readings it takes of itself |
| [xynolog-pdf-text](./pdf-text/README.md) | Not published | How a PDF becomes a text, and where each word of it is on its pages, with no reader's or OCR engine's library in it: the traits of both, and every rule of extraction |
| [xynolog-pdfium](./pdfium/README.md) | Not published | The reader of PDFs: PDFium, on the one thread every call into it is made on, and the build of it that is pinned |
| [xynolog-service](./service/README.md) | Not published | What a Rust service of a knowledge base does beside the Archivist: it follows the record, works in lanes, reads the catalog and the Archivist's own surface, confirms its knowledge base, and answers for its health |
| [xynolog-service-account](./service-account/README.md) | Not published | A service's own account at its knowledge base's issuer, read from the environment by a service that proves it with a secret |
| [xynolog-supervisor](./supervisor/README.md) | Not published | A program, linked by no crate: the supervisor of a service in its container, which restarts it when it dies, kills it when it hangs, gives up on it when it refuses to boot, and passes a stop on to it |
| [xynolog-tesseract](./tesseract/README.md) | Not published | The OCR engine: the `tesseract` program, run once for each image |
| [xynolog-text](./text/README.md) | Not published | Where a text is cut into chunks, and about how many tokens it is. It links no network crate |
| [xynolog-typst](./typst/README.md) | Not published | Typst source compiled to a PDF by the `typst` program, and where on its pages each cited claim ended |
| [xynolog-vectors](./vectors/README.md) | Not published | What a service asks of a vector index and an embedding provider, with no vendor in it: the traits, what a point is, and how a provider is asked |
| [xynolog-vectors-drivers](./vectors-drivers/README.md) | Not published | The index in memory and in a Qdrant, the providers Ollama and Voyage and a mock, each vendor behind a feature of its name, and the factory that makes the store, the reader or the provider a configuration names, a reader having no write |

## Where things are

- One Cargo workspace, rooted here: [`Cargo.toml`](./Cargo.toml) names these crates and the Rust images', beside [`Cargo.lock`](./Cargo.lock), cargo-deny's [`deny.toml`](./deny.toml) and the [`rust-toolchain.toml`](./rust-toolchain.toml) every Rust build takes its compiler from. Run `cargo` here; its build output is `target/`.
- `cargo test --workspace` here runs every crate's tests. The services, and the crates built into them (`xynolog-core`, `xynolog-http-service`, `xynolog-logging` and `xynolog-observability`), are also held to the protocol by its [conformance suites](https://github.com/xynolog/protocol/blob/main/conformance/README.md), which run against the built binaries.

The other languages, and which SDK a program installs, are in the [SDK repository](https://github.com/xynolog/sdk/blob/main/README.md).
