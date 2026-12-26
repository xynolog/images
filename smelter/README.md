# xynolog-smelter

[![codecov](https://codecov.io/gh/xynolog/images/graph/badge.svg?component=image-smelter)](https://app.codecov.io/gh/xynolog/images/components)

**The Smelter keeps a knowledge base's vector index in step with its record**, the knowledge
base's event log: it gets the text of what changed, cuts it, and has it embedded. It is a Rust
service, and the Librarian searches the index it keeps by meaning. It also
derives a PDF's *anchored text*, its text with where each word is on its page, which the
Archivist keeps. It serves `/health` on port 24101, and nothing else: everything it does is
on the bus, in the index and in the anchored-text store. The launcher starts it on
`xynolog start`.

| | |
| --- | --- |
| Image | `ghcr.io/xynolog/xynolog-smelter` |
| Port | 24101 (`/health`, and nothing else: everything it does is on the bus, in the index and in the anchored-text store) |
| Command | `/usr/local/bin/xynolog-smelter --config /etc/xynolog/smelter.json` |
| Code | Rust: [src](src) and its crate [follow](follow) in this directory, and its crates [pdf-text](../packages/rust/pdf-text/README.md), [pdfium](../packages/rust/pdfium/README.md) and [tesseract](../packages/rust/tesseract/README.md) |
| Specification | [protocol/contract/SMELTER.md](https://github.com/xynolog/protocol/blob/main/contract/SMELTER.md) |
| Judged by | [protocol/conformance/ocaml/smelter](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/smelter/README.md) |
| Published | to no package index: the image only |

## What it does

It follows eleven of the events a knowledge base records:

- **A resource**, new or copied: it reads the bytes, takes their checksum, gets their text
  (decoded, or derived from a PDF), cuts it into chunks, has every chunk embedded, writes the
  points (a point is one vector of the index, with what it was made from) and says what it
  decided.
- **An annotation**: it embeds the text the annotation quotes. The annotations of one resource
  that are waiting together are embedded in one request.
- **Archiving** takes a resource's points out.
- **A tag** rewrites the entity types a resource's points carry, and **a change to an
  annotation's body** those its point carries, each with nothing embedded.

**The index states what made it**: the embedding provider's type and its model, and the two
numbers a text is cut by. A Smelter that starts on an index made by another model or another
cut, or on one that states nothing, clears it and indexes everything again. A resource whose
bytes give no text is remembered in the index as skipped, by its bytes and their media type,
so that a start does not read it again.

`smelt:rebuild-anchors` is the one command it answers: it derives anchored text, for one
resource or for every PDF of the catalog, wherever the store has no entry. It answers
`smelt:rebuild-anchors-ok`, or `smelt:rebuild-anchors-failed` with how many of how many it
could not do.

## What it talks to

- the gateway, for the bus;
- the Archivist, for a resource's bytes and annotations, the record read by position, and the
  anchored-text store;
- its embedding provider;
- the vector index.

**The bytes arrive as they are stored**, from the Archivist's `GET /resources/{id}/content`:
every point carries the checksum of the bytes it was made from, so anything that changed them
on the way would break the check that tells a start what to index again.

**It derives the anchored text, and the Archivist keeps it.** What deriving a PDF's text came
to (the text with the place of each word, or the name the document was declined by) is kept
under the checksum of the bytes, in the Archivist's anchored-text store. The Smelter is its one
writer: it states its stamp, stores each entry and reads it back on the Archivist's own surface,
as its service account, and mounts none of it. Every other process asks the gateway for a
resource's anchored text.

## Readers wait on its signal

For each resource it is asked to index it emits `smelt:settled`: the resource, the checksum
of the bytes it read, and `indexed`, or `skipped` with the reason. A reader that has just seen
bytes recorded waits on that signal to know the index, and the anchored text, have caught up
with them. An archived resource is not indexed, and nothing is signalled of it until it is
unarchived.

**Bytes it could not read are no decision.** Nothing is signalled and the index is left as it
was; the failure is in the log, and whoever waits is left to the end of its own wait.

## When it starts

It reads its document, signs in, asks the knowledge base which it is, reaches the vector index,
opens its stream of the record and begins following it, and opens its health port.

**It serves the knowledge base its document names, and no other.** Before it reaches the
vector index it asks the knowledge base which it is (`browse:kb-requested`), and asks again
while the Archivist is not there to answer. It asks on a stream that names no command, so no
`smelt:rebuild-anchors` reaches it before it can answer one: one sent while it starts fails as
one sent where no Smelter runs. Where the knowledge base says it is another, the Smelter
refuses to start naming both by their DIDs, and where it cannot say, the Smelter refuses
saying why. Either way it has touched no collection.

**It follows the record as every follower of it does**: a cursor for each resource's log, kept
in the file its document names on the container's own disk, and a sweep of the record at its
start and each time its stream of the record opens after a drop, which takes what the stream
did not deliver.

**A resource no cursor names at its start is started by a reconcile.** After a
`xynolog start`, which makes the container again, that is every resource. A reconcile
compares what the index holds, what the catalog says the knowledge base holds, and which bytes
the anchored-text store has an entry for, and does the work that brings them together. So an
index that was cleared, and an anchored-text store that was cleared, are each mended by
starting it; an index made anew has it forget its cursors.

`/health` answers for the Smelter alone, and asks nothing of the gateway or the vector
database to answer. It reports:

- the DID of the knowledge base it serves;
- how it follows the record: the sweep, the logs a failure has stopped, the events refused,
  the stream's drops;
- how many events it has applied;
- how the reconcile ended, and what it came to;
- what its index is made by.

**A reconcile that fails does not end the service.** The failure is said in the log and at
`/health`, the Smelter goes on applying what arrives, and its start is begun again.

**The index is made as wide as the model's vectors.** Where the index has to be made, the
Smelter asks its provider for one vector to learn the width. A provider that is still
starting, or still fetching the model, is asked again; one that does not answer within a
minute ends the start.

## Configuration

It reads one document, the protocol's
[`SmelterConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/smelter/smelter_config.ml), at the path
`--config` names. The launcher writes it for the Smelter it starts, resolved, and mounts it at
`/etc/xynolog/smelter.json`. Whoever starts a Smelter another way writes the same document.

| Member | |
| --- | --- |
| `kb` | the knowledge base it serves ([`KbIdentity`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/components/schemas/kb_identity.ml)): its name and its domain |
| `gatewayUrl` | the gateway: its route to the bus |
| `identity.issuer` | where its service account signs in |
| `archivist` | where the Archivist listens: the host and the port it reads bytes from, and keeps the anchored-text store at |
| `embedding` | the embedding provider ([`EmbeddingConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/embedding/embedding_config.ml)): its kind, its model, where it is reached, and, for a provider that takes a key, the name of the variable that holds it |
| `vectors` | the vector index ([`VectorsConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/vectors/vectors_config.ml)): its kind, where it is reached, and, for a Qdrant, the name of the variable that holds the token the Smelter presents to it |
| `chunking` | the two numbers a text is cut by: a chunk's size, and how much of it the next repeats |
| `pdfsAtOnce` | how many PDFs it works on at once |
| `cursorsPath` | the file its cursors are kept in, on the container's own disk |
| `port` | the port `/health` answers on |
| `logLevel`, `logFormat` | how it logs |

Nothing the document leaves out is supplied. Its environment is its service account,
**`XYNOLOG_OIDC_CLIENT_ID`** and **`XYNOLOG_OIDC_CLIENT_SECRET`**, and each variable its
document names: for a provider that takes a key, the one that holds it, and for a Qdrant,
the one that holds its token. It signs in as itself, and the
gateway names it by its account: `did:web:<the knowledge base's domain>:agents:<its subject at
the issuer>`. The model it embeds with is no part of who it is.

**No more PDFs are worked on at once than `pdfsAtOnce` says**, however many are waiting: a
scanned page held in pixels, beside the `tesseract` process reading it, is what fills the
Smelter's memory, and the rest of what it does goes on beside them. The launcher writes the
number the knowledge base's `KnowledgeIndex` stack document states (`spec.smelter.pdfsAtOnce`).
`xynolog init` writes one there for each 2 GB of memory it gives the Smelter's container, and
at least one.

**Its telemetry goes where `OTEL_EXPORTER_OTLP_ENDPOINT` says**, as `xynolog-smelter`, naming
the knowledge base it serves by its DID (`xynolog.kb`): what every service says of its own
process, how many points its index holds (`xynolog.vector.index.size`), and a span for each
frame it sends and receives on the bus
([SMELTER.md § Telemetry](https://github.com/xynolog/protocol/blob/main/contract/SMELTER.md#telemetry)). The launcher sets the
endpoint for a stack it runs. Without it the Smelter exports nothing, unless
`OTEL_CONSOLE_EXPORTER=true` asks for its spans and metrics on stdout. Its log lines carry the
trace and the span they were written in.

Started without its document, without its account, or without a key or a token its document
names, it refuses to start: one line on stderr that begins `[fatal] `, and status 1. An index
of the kind `memory` is refused too: nothing else could search an index in the Smelter's own
memory.

**Its token may do anything in its Qdrant.** The Smelter makes its knowledge base's
collections, and deletes and makes them again when it makes its index anew, and Qdrant allows
that a token of global manage alone, so the Smelter's token reaches every knowledge base's
collections on the Qdrant it is asked of. The launcher mints it from the key it keeps for a
Qdrant it runs, and for one somebody else runs is handed it in the variable the stack's
`KnowledgeIndex` names (`spec.vectors.external.smelterToken`).
[The token cases](https://github.com/xynolog/protocol/blob/main/definitions/tables/vectors/token_cases.ml) state what it says.

## What the image carries

The binary, at `/usr/local/bin/xynolog-smelter`, on Alpine, with `tini`, the GCC runtime
(`libgcc`) and the shared `boot.sh` and supervisor. It runs as the user `xynolog`, carries no
source, and builds, installs or fetches nothing at start.

**Two engines read a PDF, and both are in the image.** PDFium reads a document's own text and
takes out the images its pages paint: the build
[`packages/rust/pdfium/pdfium.json`](../packages/rust/pdfium/pdfium.json) pins, for each
architecture, unpacked whole at `/opt/pdfium`, and loaded by the binary, which names it as a
library it needs. The `tesseract` program, with its English data, reads those images: a page with
no text of its own is read from its pixels. Neither reaches the network.
The stamp every anchored-text entry is written under names both engines' versions and not the
Smelter's, so an entry derived by other engines is derived again, and a release of the Smelter
alone derives nothing again.

## Working on it

Its five crates are members of the Rust workspace in
[packages/rust](../packages/rust/README.md):

| Crate | What it is |
| --- | --- |
| `xynolog-smelter`, [src](src) | The process: what it is started with, what it refuses to start on, the drivers it makes, its health |
| `xynolog-smelter-follow`, [follow](follow) | What it does as it follows the record: the events it applies and what each does to the index and the anchored-text store, the work a start plans ([`reconcile-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/smelter/reconcile_cases.ml)), what made the index, the rebuild of anchored text, and the lines it logs |
| `xynolog-pdf-text`, [packages/rust/pdf-text](../packages/rust/pdf-text/README.md) | A PDF's text by its class, as [`extraction-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/smelter/extraction_cases.ml) states it, from what a reader and an engine hand over, each behind a trait whose second implementation answers what a test states |
| `xynolog-pdfium`, [packages/rust/pdfium](../packages/rust/pdfium/README.md) | The reader: PDFium, on the one thread every call into it is made on. The Smelter's only `unsafe` code |
| `xynolog-tesseract`, [packages/rust/tesseract](../packages/rust/tesseract/README.md) | The engine: the `tesseract` program, run once for each image. The only crate that starts a process |

How it follows the record, what reads a resource's bytes and its annotations, how a text is
cut ([`chunk-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/text/chunk_cases.ml)),
and the vector index and the embedding providers are every Rust service's, in
[`xynolog-service`](../packages/rust/service/README.md),
[`xynolog-text`](../packages/rust/text/README.md),
[`xynolog-vectors`](../packages/rust/vectors/README.md) and
[`xynolog-vectors-drivers`](../packages/rust/vectors-drivers/README.md).

[`make test-rust`](../Makefile) runs every crate's tests, the reader's and the engine's in an
Alpine container with the `tesseract` program, its English data and the pinned PDFium
([`scripts/test-rust.sh`](../scripts/test-rust.sh)). The tests read the PDFs in the
directory [`extraction-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/smelter/extraction_cases.ml)
names as its `fixtures`, which [`make-pdf-fixtures.py`](tools/fixtures/scripts/make-pdf-fixtures.py) writes.
The [conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/smelter/README.md) holds a built Smelter to
[SMELTER.md](https://github.com/xynolog/protocol/blob/main/contract/SMELTER.md) (`make test-service-suites`).

## Building it

From the repository root:

```bash
make smelter
```

It is tagged `ghcr.io/xynolog/xynolog-smelter:local`. The images it is built from, the Rust
toolchain's and the one it runs on, are arguments of the Dockerfile, each named for its entry in
[`ci-images.json`](../ci-images.json), and the publish workflow takes the same ones
([`scripts/image_arguments.py`](../scripts/image_arguments.py)). The
[Dockerfile](Dockerfile)'s toolchain and recipe stages are the other Rust images', and its
builder builds the Smelter's binary alone (`lint:rust-images`). Its `pdfium` stage fetches the
archive the pin names, with [`fetch.sh`](../packages/rust/pdfium/fetch.sh), which checks it against the
pin's checksum. A built image is held to
[`scripts/check-document-image.sh`](../scripts/check-document-image.sh):
no source and no Node in it; with no configuration document mounted, a prompt refusal that
names the document it cannot read; and the `tesseract` program with its English data.

## Related

- [SMELTER.md](https://github.com/xynolog/protocol/blob/main/contract/SMELTER.md) — what a Smelter does, rule by rule
- [smelter conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/smelter/README.md) — holds a Smelter to
  each rule, as a process behind a real gateway, a real Archivist and a real Qdrant, with an
  embedding provider the suite plays
- [`xynolog-vectors`](../packages/rust/vectors/README.md) — the vector index and the embedding
  providers, and what the index holds
- [gateway](../gateway) — the bus it rides
- [Archivist](../archivist) — serves the bytes, keeps the anchored-text store the Smelter
  writes to, and answers every read of it
- [Librarian](../librarian) — searches the index it writes
- [Weaver](../weaver) — the other projection: the same shape, a graph instead of vectors
