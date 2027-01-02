# xynolog-archivist

**The Archivist keeps Xynolog's system of record**: the event log, of which everything else — views,
graph, vectors — is a projection. It appends to that record, serves it, and is **the only process
that touches the knowledge base tree**; every other service reaches it over the wire. It is a Rust
service that serves HTTP on port 24103, and the launcher starts it with `xynolog start`.

| | |
| --- | --- |
| Image | `ghcr.io/xynoros/xynolog-archivist` |
| Port | 24103 |
| Command | `/usr/local/bin/xynolog-archivist --config /etc/xynolog/archivist.json` |
| Code | Rust: [src](src) in this directory, and its crates [archivist-answers](../packages/rust/archivist-answers/README.md), [archivist-record](../packages/rust/archivist-record/README.md) and [archivist-staging](../packages/rust/archivist-staging/README.md) |
| Specification | [protocol/contract/ARCHIVIST.md](https://github.com/xynolog/protocol/blob/main/contract/ARCHIVIST.md) |
| Judged by | [protocol/conformance/ocaml/archivist](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/archivist/README.md) |
| Published | to no package index: the image only |

## What it does

The binary ([src](src)) composes three crates of its own and the crates the Rust services share:

- [archivist-answers](../packages/rust/archivist-answers/README.md) — what it answers, over the bus and over
  HTTP, and what it appends. The binary signs in, opens the record and hands it over.
- [archivist-record](../packages/rust/archivist-record/README.md) — the event log, the views and the
  projections, and where each is filed. It reaches no network and runs no program; CI checks that
  it links no HTTP client or server, no broker and no git library.
- [archivist-staging](../packages/rust/archivist-staging/README.md) — the staging drivers: git, and none
  for a knowledge base that does not sync git. The only place git is run.

Its six jobs move together on purpose:

- **It appends events** to the event log. It is the only process that does. A command's events for one
  stream are written together and flushed to the disk before a view holds them, any is published or the
  command is answered. When the log cannot be flushed, what was written is taken back and the process
  ends with status 1. Storage that cannot flush a directory stops nothing: each start there logs that
  a power cut may take new files.
- **It writes content** to the working tree, flushed before the event that names it, and lets no
  caller name a hidden place there: the event log, the project file and git's own files are in such
  places. A file made for a conversation, a message or a text a model was given, it names itself, in
  such a place, and only that file's own upload ever puts it right. It names an anchored text's too,
  which a newer one of the same content is written over.
- **It keeps each conversation** as a log of its own: who said what after what, and each run of a
  model that answered, with what the model was shown, the tools it called and how it ended. A message
  and a text a model was given are resources, which people annotate and find as any other, but whose
  content never changes.
- **It stages change** where a person can commit it.
- **It keeps the materialized views** up to date with the log, and rebuilds them at startup. A
  resource's view is what the events of its stream add up to.
- **It serves browse requests** from the log, the views and the working tree. It reads no graph,
  no vector index and no embedding provider: a read that needs one is discovery, and the
  [Librarian](../librarian)'s. It holds every resource's description in memory
  ([catalog.rs](../packages/rust/archivist-record/src/catalog.rs)), so that the list of resources and the files of a directory
  are answered without reading the views.

**The startup rebuild also reaps.** It replays the log and writes a view for every resource it
finds, then **deletes the views the log no longer justifies**. Without that step the pass is
upsert-only, and a log rewrite leaves views behind that nothing ever clears — the Weaver's
catalog is those views, so it spends every boot trying to heal resources that no longer exist.
A view whose rebuild *threw* is kept rather than reaped: a transient read failure must not read
as "the log does not justify this." So are the entries of its files in the storage-uri index, where
no other resource has the place, so that nobody is given the place meanwhile. The rebuild logs how
many views it reaped.

**Why these cannot be split.** The events and views that are written are the ones browse reads;
separating them opens a cross-process read-after-write window over the same state. And git is
single-writer — the Archivist's staging driver runs it, so two processes on one index means
`index.lock` contention, a hard failure rather than a retry. The Archivist owns the tree and is
the only process that stages into it.

**A knowledge base need not be a git repository.** Without `git.sync: true` in its committed
project file the Archivist runs no git, and reports no branch. A project file that says
`git.sync: true` over a tree that is not a git checkout stops the Archivist at boot, naming the tree
and the two ways out: `git init`, or `git.sync` set to `false`.

## What it talks to

**The bus, through the gateway.** The Archivist is a client of the gateway's bus: it subscribes
with `POST /bus/subscribe` (SSE) and publishes with `POST /bus/emit`. Every command it handles
(creating resources and annotations among them) and every `browse:*` read it answers passes
through the gateway, whether the gateway's bus runs in-process or on NATS. The Archivist never
connects to NATS. It publishes each persisted event the same way, as an ordinary event: once
globally, and once scoped to its resource when it names one. See [EVENT-BUS.md](https://github.com/xynolog/protocol/blob/main/contract/EVENT-BUS.md).

**HTTP, for bytes and a few reads of the record.**

| Route | What it does | Called by |
| --- | --- | --- |
| `GET /health` | liveness; the only unauthenticated path | health checks |
| `POST /resources` | stores an upload, multipart as the client sent it, and records the resource for the principal named in `Xynolog-Principal`, with the address its content came from and how that was learned when it carries `originatedFrom`; or, when it carries `cloneToken`, as a copy, which has no such address; records with either what it was made with, when it says so in `instrument`; answers `{resourceId}`. Its `Idempotency-Key` decides the resource's id, or its job does when it is for one, so an upload sent again is answered with the resource its first attempt made, whose display is not stored again; 422 when it carries other fields, another `instrument` or other bytes of the display. Its further `representation` parts are added to the resource, each with its own `instrument`, those it holds already passed over; an upload that brings any, makes a copy, or is for a job, has the working tree to itself until its resource is recorded: other uploads wait, and so do the commands that take a file into the record. 400 names what is wrong with the upload; 412 is for a job, or an attempt at one, that the principal does not hold; 409 is for a file of the upload, its display or a further one, whose place is taken, by whatever name of it, and refuses the whole upload; 500 says why a file could not be stored, or why the record refused the resource, or one of its further files once the resource was recorded, which the same upload sent again then adds | the gateway, for `POST /resources` |
| `POST /resources/:id/representations` | adds a file to a resource, for the principal named in `Xynolog-Principal`, with what it was made with when it says so in `instrument`; answers `{representation}`, the one the resource holds already, with the `instrument` that one has, when it has these bytes. It replaces no file: 409 when another is at its place, or a resource holds one there, by whatever name of it. With `rel` `anchored-text` it adds the text of a file whose bytes are not their own text, such as a PDF: read from the content `contentChecksum` names, in place of the text `replaces` names, and at a place the Archivist chooses. 400 when it is no anchored text, or none of a content this resource has had; 412 when it is for a job, or an attempt at one, that the principal does not hold, and 400 when that job does not ask for this text; 409 when that content has another text than the one it replaces | the gateway, for the same path |
| `PUT /conversations/:conversationId/turns/:turnId` | stores a message, records it as a resource made for its conversation, and adds the turn it is; answers `{resourceId}`. The same message sent again to its turn is answered with the same resource, records nothing, and puts its file right where that has changed; 422 when another is recorded there, 409 when the turn cannot come where it says it does or its run is over or not there, 400 for a malformed upload or id | the gateway, for the same path |
| `POST /given-texts` | stores a text a model is given, its instructions or the definitions of its tools, once for all who give it, under the checksum of its content; answers `{resourceId}`. 422 when the same text is recorded as the other kind | the gateway, for the same path |
| `GET /conversations/:conversationId` | a conversation: its title, its turns and its runs, from its log; 404 when there is no such conversation | the gateway, for the same path |
| `GET /conversations/:conversationId/runs/:runId` | one run of a model, with each step of it: what it said, the tools it called, and what each returned; 404 says whether it is the conversation or the run that is not there | the gateway, for the same path |
| `GET /resources/:id/content` | the representation of a resource that `?checksum=` names, or the one the read's `Accept` prefers, which is its display where that takes anything: its bytes, streamed, with its stored media type, the whole or the range a `Range` asks for; 406 where the `Accept` allows none, whose `code` says whether to come back for one. Where the `Accept` names `application/ld+json`, the resource's linked-data description: the resource and its annotations | the gateway, for `GET /resources/:id`; the Librarian and the Smelter, directly |
| `GET /resources/:id/annotations` | a resource's annotations, the principals they mention named, and how many there are; 404 when there is no such resource | the gateway, for `GET /resources/:id/annotations`; the Smelter, directly |
| `GET /events` | every stream of the event log that has an event, by its name (`resources/<id>`, `vocabulary`, `principals/<DID>`, `conversations/<id>`), each with the sequence number of its last event | a service that follows the record, when it starts and each time its stream opens again |
| `GET /events/resources/:resourceId?fromSequence=N` | a resource's events from a sequence number, at most `maxEvents` of them, and the sequence number of its last event | the gateway, when a client resumes its subscription with a `lastEventId`, and for where a scope begins when it sends none; a service that follows the record, for what its stream did not deliver |
| `GET /events/vocabulary?fromSequence=N` | the vocabulary's events, read the same way | a service that follows the vocabulary's log |
| `GET /events/principals/:principalDid?fromSequence=N` | the events of one person or agent, read the same way; the DID is one segment, percent-encoded | a service that follows the principals' logs |
| `GET /events/conversations/:conversationId?fromSequence=N` | a conversation's events, read the same way | a service that follows the conversations' logs: the Weaver |

The contract is [protocol/specs/src/archivist/openapi.json](https://github.com/xynolog/protocol/blob/main/definitions/archivist/openapi.ml): every
status each route answers and its body — a missing resource's bytes are a 404 whose `code` is
`resource` or `representation` — and the headers. The Archivist's conformance suite checks every
reply against it, and the gateway's holds its stand-in Archivist to it.

A browser never calls these: its requests go to the gateway, which calls them with its own
credential.

**Every caller holds `xynolog-service`.** Everything but `/health` requires a bearer token from
the knowledge base's identity provider carrying the `xynolog-service` role. Each caller gets one
with its own service account. Every refusal is answered as the `unauthorized` row of
[archivist/messages.ml](https://github.com/xynolog/protocol/blob/main/definitions/tables/archivist/messages.ml) states: its status, with its `absent`
challenge where no token was presented, and its `presented` challenge where one was and was refused.

The principal headers on `POST /resources` and on `POST /resources/:id/representations` are believed because the caller holds the
`xynolog-service` role: only the stack's own services call this surface, and the gateway is the one
that verified the person.

**Standing rule: this surface serves content, and nothing else** — the KB tree, each resource's
linked-data description, and a conversation and its runs. Those are the answers whose size follows
the document's, and the bus is for messages of bounded size. Every other `browse:*`, and `match:*`
and `gather:*`, stay on the bus. An endpoint that is none of these does not belong here.

## What it owns on disk

**It is the only container that mounts the knowledge base**, pinned by
`TestExactlyOneContainerMountsTheKB` in the launcher. `/kb` is the working tree (the document's
`root`): the resources, and the event log, where the `streams` of
[archivist/layout.ml](https://github.com/xynolog/protocol/blob/main/definitions/tables/archivist/layout.ml)
place it: a log for each resource, in the resource's own directory beside its anchored texts, one
for the vocabulary, one for each person or agent, and one for each conversation, in the
conversation's own directory beside the files of its messages. Of the `files` there, the Archivist
names three kinds itself: a `message`, a text given to a model (`givenText`), and an `anchoredText`,
whose name is the checksum of the content it was read from. An event file anywhere else in the
knowledge base's folder, the `folder` there, stops the Archivist from starting, with a message that
names the file. The views it derives from the log go to the state volume (the document's
`stateHome`), at its top; the Librarian reads what it needs of them over the bus. No other container
mounts the state volume either. [Where a knowledge base lives on
disk](https://github.com/xynoros/docs/blob/main/architecture/FILESYSTEM.md) has the layout.

## When it starts

It starts **after the gateway** (it asks the gateway who it is as it signs in, and then which
knowledge base it serves, refusing to start where that is not its tree's) and **before the worker
and the Smelter**, which read the bytes it serves, the worker through the gateway. Its `/health`
answers only once it has booted, which is what makes that ordering enforceable.

## Configuration

It reads one configuration document, an
[`ArchivistConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/archivist/archivist_config.ml), from the path its
`--config` flag names; the image passes `/etc/xynolog/archivist.json`. The document names the
gateway, the issuer, the knowledge base's root, the state volume, the engine for each job and each
Librarian actor, the port, and the staging bounds. Mount the knowledge base and the state volume
where the document says they are. The knowledge base may be on any file system that holds a git
clone. It needs no hard links.

**Its own service account.** Set `XYNOLOG_OIDC_CLIENT_ID` and `XYNOLOG_OIDC_CLIENT_SECRET` to its
service account at the knowledge base's issuer. The token the issuer grants it is its bearer at
the gateway, and it requires a token of the same kind on its own surface.

**`skipRebuild`** in the document skips the startup view rebuild, and with it the reap: the views
and the storage-uri index are served as they are found, whichever version of the Archivist wrote
them, and views the log no longer justifies survive, until a rebuild runs or
`xynolog clean --store state` clears them. The log is flushed at every start, and the views never
are: after changing the image, or after the machine has stopped without warning, start it once
without `skipRebuild`.

## What the image carries

The binary, at `/usr/local/bin/xynolog-archivist`, with `tini`, the shared
[supervisor](../packages/rust/supervisor/README.md) and the program `git`, which trusts the
knowledge base's working tree, mounted at `/kb`. Of Alpine it has only what those need
(`archivist/runtime.Dockerfile`): no shell, and nothing to install a package with. So `git` runs
no hook or filter that is a shell's. It runs as the user `xynolog`, carries no source, and
builds, installs or fetches nothing at start.

## Working on it

Its four crates, `xynolog-archivist`, `xynolog-archivist-answers`, `xynolog-archivist-record` and
`xynolog-archivist-staging`, are members of the Rust workspace in
[packages/rust](../packages/rust/README.md). From there,

```bash
cargo test -p xynolog-archivist -p xynolog-archivist-answers -p xynolog-archivist-record -p xynolog-archivist-staging
```

runs their tests. The [conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/archivist/README.md) holds a
built Archivist to [ARCHIVIST.md](https://github.com/xynolog/protocol/blob/main/contract/ARCHIVIST.md) (`make test-service-suites`).

## Building it

From the repository root:

```bash
make archivist
```

It is tagged `ghcr.io/xynoros/xynolog-archivist:local`. The images it is built from, the Rust
toolchain's and the one it runs on, are arguments of the Dockerfile, each named for its entry in
[`ci-images.json`](../ci-images.json), and the publish workflow takes the same ones
([`scripts/image_arguments.py`](../scripts/image_arguments.py)). The
[Dockerfile](Dockerfile)'s build stages are the gateway's,
the dispatcher's, the Weaver's, the Librarian's and the Worker's too, and build all
six binaries; its toolchain and recipe stages are the Smelter's as well (`lint:rust-images`). A built image is
held to
[`scripts/check-document-image.sh`](../scripts/check-document-image.sh):
no source and no Node in it, and, with no configuration document mounted, a prompt refusal
that names the document it cannot read.

## Related

- [Librarian](../librarian) — the deliberate pair: the Archivist holds the record and answers
  *"what is there?"*; the Librarian searches it and answers *"what is relevant?"*
- [Knowledge System](https://github.com/xynoros/docs/blob/main/architecture/KNOWLEDGE-SYSTEM.md) — the actors and the stores
- [Where a knowledge base lives on disk](https://github.com/xynoros/docs/blob/main/architecture/FILESYSTEM.md) — the working
  tree, the event log, and what is derived from them
- [Service catalog](https://github.com/xynoros/docs/blob/main/operator/services/OVERVIEW.md) — what it mounts and reaches, beside
  the other services
