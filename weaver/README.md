# xynolog-weaver

[![codecov](https://codecov.io/gh/xynolog/images/graph/badge.svg?component=image-weaver)](https://app.codecov.io/gh/xynolog/images/components)

**The Weaver keeps the graph in step with the record.** The record is a knowledge base's event
log, which the [Archivist](../archivist) keeps; the graph is a graph database, Neo4j where the
[launcher](https://github.com/xynolog/cli) runs it. The Weaver follows the recorded events that change
what the graph holds, applies each to the graph, and says how far it has got. It is a Rust
service that answers `/health` on port 24102, and the launcher starts it with a knowledge base's
other services (`xynolog start`).

| | |
| --- | --- |
| Image | `ghcr.io/xynolog/xynolog-weaver` |
| Port | 24102 (`/health`, and nothing else: everything it does is on the bus and in the graph) |
| Command | `/usr/local/bin/xynolog-weaver --config /etc/xynolog/weaver.json` |
| Code | Rust, in this directory: [src](src), and its crate [follow](follow) |
| Specification | [protocol/contract/WEAVER.md](https://github.com/xynolog/protocol/blob/main/contract/WEAVER.md) |
| Judged by | [protocol/conformance/ocaml/weaver](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/weaver/README.md) |
| Published | to no package index: the image only |

## What it does

[WEAVER.md](https://github.com/xynolog/protocol/blob/main/contract/WEAVER.md) states what a Weaver does, rule by rule; the
[weaver conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/weaver/README.md) holds a Weaver to each rule,
as a process behind a real gateway, a real Archivist and a real Neo4j.

It follows the record as every follower of it does
([TRANSPORT-CONTRACT.md § What repairs a passing frame](https://github.com/xynolog/protocol/blob/main/contract/TRANSPORT-CONTRACT.md#what-repairs-a-passing-frame)):
it keeps a cursor for each resource's log and each conversation's, the last event of it taken,
moved one event at a time; and it sweeps the record for what it missed at its start and each
time its stream opens again. Its fold, what each event does to the graph, applies ten events and
takes every other as nothing:

- `yield:created`, `mark:archived`, `mark:unarchived`: a resource, and whether it is archived
- `mark:added`, `mark:removed`, `mark:body-updated`: an annotation, its link to another
  resource and its entity tags
- `mark:entity-tag-added`, `mark:entity-tag-removed`: a resource's entity types
- `yield:turn-added`: a turn of a conversation, the turn it comes after and the resource that is
  its message
- `conversation:run-started`: the texts a model was given in a conversation

That graph is what the [Librarian](../librarian) answers
[`gather.referencedBy`](https://github.com/xynolog/protocol/blob/main/contract/flows/GATHER.md) from, and what gather's
knowledge-graph traversal walks.

**The graph says what the record says.** A resource is dated when its event was recorded, and
attributed to whom the event records. An annotation is by the creator its event records, who
asked for it, and never by whoever sent the event; it is held with who made it and what they
say they made it with. Of a resource, those two are the views' to keep. An agent is held as
who it is, without a name, a person and software alike: the name is the directory's, which the
Archivist joins onto every read
([WEAVER.md § What the graph holds](https://github.com/xynolog/protocol/blob/main/contract/WEAVER.md#what-the-graph-holds)).

**`weave:rebuild` is the one command it answers:** for one resource or for the whole graph, its
conversations included, one at a time, answered with `weave:rebuild-ok` or `weave:rebuild-failed`. A
rebuild that stopped at an event it could not apply answers that it failed.

## What it talks to

It mounts no piece of the knowledge base and no state, and reaches three things:

- the gateway, for the bus ([EVENT-BUS.md](https://github.com/xynolog/protocol/blob/main/contract/EVENT-BUS.md))
- the Archivist's own HTTP surface, for the record by position and a resource's annotations
- the graph database

## Readers wait on its signals

Each time it has taken more of a resource's log it emits `weave:applied`, with the resource and
the sequence number it has reached. The Librarian keeps those, and the read-after-write barrier
in gather's knowledge-graph build waits on that signal before it reads the graph again.

So a stopped Weaver is not a quiet degradation. A read that needs a node just written waits at
the barrier and then fails: the graph stays as it was, and a gather finds nothing new to walk.

## When it starts

It reads its document, signs in, asks the knowledge base which it is, connects to the graph
database, begins following the record, opens its health port, sweeps the record once its stream
is open, and once that sweep is done runs reconcile. `/health` reports the knowledge base it
serves by its DID, how it follows the record and how reconcile ended.

**It serves the knowledge base its document names, and no other.** Before it connects to the
graph database it asks the knowledge base which it is (`browse:kb-requested`), and asks again
while the Archivist is not there to answer. It asks on a stream that names nothing it answers,
so no `weave:rebuild` reaches it before it can answer one. Where the knowledge base says it is
another, the Weaver refuses to start naming both by their DIDs, and where it cannot say, the
Weaver refuses saying why. Either way it has read and written nothing of the graph.

**Its first sweep** takes what was recorded while it was not running: from the cursors it kept,
or every log from its first event where it kept none. **Reconcile** then compares the graph with
what the record says: each resource with its view (the Archivist's current state of it), and each
conversation with its log. It rebuilds from the record any the graph holds wrongly: the backstop
for what following the record cannot see, such as a graph volume that was wiped.

**An event whose applying fails stops its log, and does not end the service.** It is
said in the log, counted at `/health` (`stopped`), and taken on by the next sweep; every other
log goes on. An event the graph cannot take as recorded is refused instead: taken as
nothing, and counted (`refused`). A reconcile that fails is said in the log and at `/health`.
Those log lines are the signal that the graph may be behind.

**An orphaned view is reported, not healed.** A resource the Archivist's catalog lists and the
record holds no events for cannot be rebuilt, so reconcile counts it as `orphaned`. It means
history was rewritten without the views being made again; `xynolog clean --store state` clears
them.

## Configuration

It reads one document, the protocol's
[`WeaverConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/weaver/weaver_config.ml), at the path `--config`
names. The launcher writes it for the Weaver it starts, resolved, and mounts it at
`/etc/xynolog/weaver.json`. Whoever starts a Weaver another way writes the same document.

| Member | |
| --- | --- |
| `kb` | the knowledge base it serves ([`KbIdentity`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/components/schemas/kb_identity.ml)): its name and its domain |
| `gatewayUrl` | the gateway: its route to the bus |
| `identity.issuer` | where its service account signs in |
| `archivist` | where the Archivist listens: it reads the record by position there, and a resource's annotations |
| `graph` | the graph database ([`GraphConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/graph/graph_config.ml)): its kind, where it is reached, and the name of the variable that holds its password |
| `cursorsPath` | the file it keeps its cursors in ([`CursorsPath`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/components/schemas/cursors_path.ml)) |
| `port` | the port `/health` answers on |
| `logLevel`, `logFormat` | how it logs |

Its environment holds its service account, `XYNOLOG_OIDC_CLIENT_ID` and
`XYNOLOG_OIDC_CLIENT_SECRET`, and the one variable its document names for the graph database's
password (`NEO4J_PASSWORD`, for a Neo4j the launcher runs). It signs in as itself, and the
gateway names it by its account: `did:web:<the knowledge base's domain>:agents:<its subject at
the issuer>`.

**Its telemetry goes where `OTEL_EXPORTER_OTLP_ENDPOINT` says**, as `xynolog-weaver`, naming the
knowledge base it serves by its DID (`xynolog.kb`): what every service says of its own process,
and a span for each frame it sends and receives on the bus
([WEAVER.md § Telemetry](https://github.com/xynolog/protocol/blob/main/contract/WEAVER.md#telemetry)). The launcher sets the
endpoint for a stack it runs. Without it the Weaver exports nothing, unless
`OTEL_CONSOLE_EXPORTER=true` asks for its spans and metrics on stdout. Its log lines carry the
trace and the span they were written in.

Started without its document, without its account or without that password, it refuses to
start: one line on stderr that begins `[fatal] `, and status 1. A graph of the kind `memory` is
refused too: a graph in the Weaver's own memory could not be shared with a reader.

**Its cursors are never a correctness input.** The launcher has it keep them in the container's
own temporary directory, never in the knowledge base, so they last as long as the container
does. A Weaver that finds none takes the whole record again and ends with the same graph.

## What the image carries

The binary, at `/usr/local/bin/xynolog-weaver`, on Alpine, with `tini` and the shared
`boot.sh` and supervisor. It runs as the user `xynolog`, carries no source, and builds,
installs or fetches nothing at start.

**Every graph database's store is in the binary:** Neo4j's, over Bolt or the Query API as its
address's scheme says, and JanusGraph's, over HTTP
([`xynolog-graph-drivers`](../packages/rust/graph-drivers/README.md)). The image is not rebuilt
to be pointed at another database. The launcher writes its document for Neo4j alone, the one
graph database it runs. The Librarian reads either.

## Working on it

Its two crates are members of the Rust workspace in
[packages/rust](../packages/rust/README.md):

| Crate | What it is |
| --- | --- |
| `xynolog-weaver`, [src](src) | The process: what it is started with, what it refuses to start on, the store it makes, its health |
| `xynolog-weaver-follow`, [follow](follow) | What it does as it follows the record: the fold, what each event asks of the graph ([`fold-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/weaver/fold_cases.ml)), the reconcile a start ends with, the rebuild it answers, and the lines it logs. It reaches the graph through `xynolog-graph`'s traits |

How it follows the record, and what reads the record and a resource's annotations, are every
Rust service's, in [`xynolog-service`](../packages/rust/service/README.md). What the graph holds,
and the stores, are [`xynolog-graph`](../packages/rust/graph/README.md)'s and
[`xynolog-graph-drivers`](../packages/rust/graph-drivers/README.md)'.

[`make test-rust`](../Makefile) runs every crate's tests. They start no graph database: the
follow crate's run over a graph in the process, and the binary's run the process against an
issuer, a gateway and a knowledge base stood in for over HTTP. The stores are held against a real
server by `make test-neo4j-live` and `make test-janusgraph-live`. The
[conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/weaver/README.md) holds a built Weaver to
[WEAVER.md](https://github.com/xynolog/protocol/blob/main/contract/WEAVER.md), beside a real gateway, Archivist and Neo4j
(`make test-service-suites`).

## Building it

From the repository root:

```bash
make weaver
```

It is tagged `ghcr.io/xynolog/xynolog-weaver:local`. The images it is built from, the Rust
toolchain's and the one it runs on, are arguments of the Dockerfile, each named for its entry in
[`ci-images.json`](../ci-images.json), and the publish workflow takes the same ones
([`scripts/image_arguments.py`](../scripts/image_arguments.py)). The
[Dockerfile](Dockerfile)'s build stages are the gateway's,
the Archivist's, the dispatcher's, the Librarian's and the Worker's too, and build all
six binaries; its toolchain and recipe stages are the Smelter's as well (`lint:rust-images`). A built image is
held to
[`scripts/check-document-image.sh`](../scripts/check-document-image.sh):
no source and no Node in it, and, with no configuration document mounted, a prompt refusal
that names the document it cannot read.

## Related

- [WEAVER.md](https://github.com/xynolog/protocol/blob/main/contract/WEAVER.md) — what a Weaver does, rule by rule
- [`xynolog-graph`](../packages/rust/graph/README.md) — what the graph holds, and what a store of it does
- [Gateway](../gateway) — the bus it rides
- [Librarian](../librarian) — the reader whose barrier waits on its signals
- [Archivist](../archivist) — the record it reads, by position, and a resource's annotations
- [Smelter](../smelter) — the other projection: the same shape, vectors instead of a graph
