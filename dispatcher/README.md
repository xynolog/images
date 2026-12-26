# xynolog-dispatcher

**Where a worker asks what to do and reports back.** The dispatcher owns a knowledge base's job
queue: a [worker](../worker) claims each job here and reports its progress and outcome here. It
is a Rust service. It serves `GET /health` on port 24105 and nothing else; all its real traffic is
the gateway's [bus](https://github.com/xynolog/protocol/blob/main/contract/EVENT-BUS.md). The launcher (`xynolog start`) starts it.

| | |
| --- | --- |
| Image | `ghcr.io/xynolog/xynolog-dispatcher` |
| Port | 24105 (`/health`, and nothing else: everything it answers is on the bus) |
| Command | `/usr/local/bin/xynolog-dispatcher --config /etc/xynolog/dispatcher.json` |
| Code | Rust: [src](src) in this directory, and its crates [dispatcher-handlers](../packages/rust/dispatcher-handlers/README.md) and [dispatcher-jetstream](../packages/rust/dispatcher-jetstream/README.md) |
| Specification | [protocol/contract/JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md) |
| Judged by | [protocol/conformance/ocaml/dispatcher](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/dispatcher/README.md) |
| Published | to no package index: the image only |

## What it does

It answers the `job:*` lifecycle commands — create, claim, progress, checkpoint, complete,
fail, cancel, status — and lists the jobs the queue has, a page at a time: every open one, and
each that ended within the retention window (`timing.retentionMs`). It dispatches and records; it
does not perform (that is the worker).

**It tells everyone how each job stands.** Each change it writes of a job, but for a checkpoint,
is announced on `job:announce` with the whole job, and so is the queue's letting go of one, which
is the last said of it. A client that lists the jobs and then takes what it hears has them all as
they are, and asks for none again. An announcement the gateway does not take is sent again, with the
job as it stands by then, when the queue next extends its leases (`timing.ackWaitMs / 4`): the lease
on a job that has ended is kept until its end is announced, so a dispatcher that starts in the
place of one that stopped announces it.

**A control plane, not a conduit.** The dispatcher answers *what work is available* and *what a
worker has been assigned*. Content bytes and the resulting annotations never flow through it. A
worker claims a job here, reads content through the [gateway](../gateway), writes annotations to
the [Archivist](../archivist) over the bus, and tells the dispatcher only that it finished.
Results never route back through it, though it knows the job: that would turn a control plane
into a conduit for the knowledge base's content.

**The dispatcher is the seam a foreign worker walks through.** A worker that is not ours
reaches it over the bus with an HTTP endpoint and a token, and needs nothing else — no broker
credential, no knowledge-base mount.

### What it is made of

Three crates of the repository's Rust workspace, split so the broker stays behind an interface:

| Crate | Path | What |
| --- | --- | --- |
| `xynolog-dispatcher-handlers` | [`packages/rust/dispatcher-handlers`](../packages/rust/dispatcher-handlers/README.md) | The `JobQueue` trait and the ten handlers, generic over the queue, and what each change makes of a job's record, whatever queue holds it, and whether everyone is told. No NATS in its dependencies: `scripts/check-broker-boundary.mjs` checks it. |
| `xynolog-dispatcher-jetstream` | [`packages/rust/dispatcher-jetstream`](../packages/rust/dispatcher-jetstream/README.md) | The queue on JetStream: the one implementation of the trait, and the only code here that names the broker (`lint:broker-boundary`). It has the queue's clocks: the leases, the sweep, retention, and what is yet to be announced. |
| `xynolog-dispatcher` | [`src/`](src) | The binary: reads its document, signs in, opens the queue, and answers the bus through the SDK's bus client (`xynolog`) over its HTTP transport (`xynolog-http-transport`), with `xynolog-observability`'s telemetry and `xynolog-logging`'s log lines, and answers `GET /health` through `xynolog-service`'s health endpoint. |

## What it talks to

Three things, and nothing else:

- **The gateway's bus**, in and out. SSE (server-sent events) in for the ten `job:*` command
  channels and the four that answer the two reads below; `POST /bus/emit` out for every reply, for the
  `job:assign` that follows a claim (the Stower records it as `job:assigned` on the
  resource's stream), for `job:announce`, for `job:queued`, the queue's own broadcast that wakes
  parked workers, and for `job:conclude`, which says that the dispatcher concluded a job itself:
  one it cancelled, or one whose worker went silent, retried or not (the Stower records that as
  `job:cancelled` or `job:failed`).
- **The messaging broker (NATS JetStream), directly**, for the queue itself. Job state lives
  in JetStream, in the layout [protocol/specs/src/jobs/storage.json](https://github.com/xynolog/protocol/blob/main/definitions/tables/jobs/storage.ml)
  states, so the dispatcher holds no state tree and mounts nothing.
- **The Archivist, over the bus**, for the two validations `job:create` makes: the knowledge
  base's registered entity types (`browse:entity-types-requested`) and tag schemas
  (`browse:tag-schemas-requested`). It asks the service that owns those projections rather than
  mounting them. The one piece of knowledge-base vocabulary that travels the control plane is
  the resolved tag schema, embedded into a tagging job's params beside its `schemaId` so the
  worker stays independent of the registry.

## A claim is authorized, not just authenticated

`job:claim` is admitted only when the caller's token carries the `xynolog-worker` role. The
issuer grants that role to workers' accounts; the gateway forwards the roles the caller's
token carries on the frame as `_roles` — set or cleared on every emit, so a caller cannot supply
it. A worker's account carries `xynolog-worker` and no other role. Each of the knowledge base's
other services carries `xynolog-service`, which admits no claim, so the Archivist's or the
Smelter's token is refused here exactly as a person's is
([RBAC.md](https://github.com/xynolog/protocol/blob/main/contract/RBAC.md#two-roles)).

That is what makes the seam foreign-worker-shaped: admitting a worker that is not ours means
granting its client the role at the issuer, and nothing in this service changes.

A claim that finds nothing pending is declined on `job:claim-failed`; it is not an error. The
two verdicts a worker's claim loop must tell apart travel as `CommandError.code`:

- `none-pending` — park until a wake-up.
- `unauthorized` — this credential can never claim; stop, loudly.

A refusal carrying neither is unclassified — a malformed record or a missing injection — and
the consumer logs it.

A worker whose account lacks the role signs in, and can never claim: each of its claims is
declined `unauthorized`.

## Exactly one per knowledge base

The dispatcher subscribes to the bus as a fan-out client, like every sidecar — not as a
competing-consumer group. A second dispatcher on the same knowledge base would also receive
every `job:create` and create a second job record. The launcher runs one; nothing in the
service enforces it. Workers, by contrast, may be many: a claim is atomic in the queue, so
concurrent workers never share a job.

## Configuration

One document, `DispatcherConfig` in [protocol/specs/](https://github.com/xynolog/protocol/blob/main/definitions/schemas/dispatcher/dispatcher_config.ml),
at the path `--config` names. The launcher writes it, resolved, and mounts it where the image's
`CMD` passes it: `/etc/xynolog/dispatcher.json`. Started without `--config`, or with a path that
names no file, the dispatcher refuses to start and says which; a document that is not its schema's
is refused for its first fault, named by the way to its member. **Secrets are never values in it:**
a field that needs one names the environment variable holding it.

Every other variable it reads, what sets it and what it changes, is in
[`protocol/specs/src/service-environment/variables.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/service_environment/variables.ml).
Among them:

- **`XYNOLOG_OIDC_CLIENT_ID`** / **`XYNOLOG_OIDC_CLIENT_SECRET`** — this process's own service
  account at the knowledge base's issuer. It exchanges them for an issuer token, which is its
  bearer at the gateway.
- `XYNOLOG_BUS_LOG`.
- The telemetry variables.

## What the image carries

The binary, at `/usr/local/bin/xynolog-dispatcher`, on Alpine, with `tini` and the shared
`boot.sh` and supervisor. It runs as the user `xynolog`, carries no source, and builds,
installs or fetches nothing at start.

## Working on it

The judge of all three crates is the black-box suite in
[`protocol/conformance/ocaml/dispatcher`](https://github.com/xynolog/protocol/tree/main/conformance/ocaml/dispatcher), which drives the binary as
a process on the wire (`make test-service-suites`).

The suite reaches the dispatcher through a gateway, which refuses a payload that is not its
channel's before it is published. What the dispatcher does with a frame, or a stored record, that
does not decode is therefore held below the bus, by the crates' own tests:
[`dispatcher-handlers/tests`](../packages/rust/dispatcher-handlers/tests), the handlers over a queue
that records what it is asked, and the unit tests of
[`dispatcher-jetstream/src/lib.rs`](../packages/rust/dispatcher-jetstream/src/lib.rs). So is what
each change writes over a job's record, which decides who is said to have cancelled a job, whether
its worker is still thought to live, and whether everyone is told
([`dispatcher-handlers/tests/transitions.rs`](../packages/rust/dispatcher-handlers/tests/transitions.rs));
which job is announced next, and when a lease can be settled
([`dispatcher-jetstream/src/announcing.rs`](../packages/rust/dispatcher-jetstream/src/announcing.rs));
and which of a job's progress reports is written
([`dispatcher-jetstream/src/reports.rs`](../packages/rust/dispatcher-jetstream/src/reports.rs)).

## Building it

From the repository root:

```bash
make dispatcher
```

It is tagged `ghcr.io/xynolog/xynolog-dispatcher:local`. The images it is built from, the Rust
toolchain's and the one it runs on, are arguments of the Dockerfile, each named for its entry in
[`ci-images.json`](../ci-images.json), and the publish workflow takes the same ones
([`scripts/image_arguments.py`](../scripts/image_arguments.py)). The
[Dockerfile](Dockerfile)'s build stages are the gateway's,
the Archivist's, the Weaver's, the Librarian's and the Worker's too, and build all
six binaries; its toolchain and recipe stages are the Smelter's as well (`lint:rust-images`). A built image is
held to
[`scripts/check-document-image.sh`](../scripts/check-document-image.sh):
no source and no Node in it, and, with no configuration document mounted, a prompt refusal
that names the document it cannot read.

## Related

- [protocol/contract/JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md) — what it does, channel by channel
- [protocol/contract/WORKER-CONTRACT.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-CONTRACT.md) — the worker's side, which every SDK has
- [xynolog-worker](../worker) — the executor, and a client of this service
- [xynolog-archivist](../archivist) — keeps the record: the bytes a worker reads through the gateway, and the annotations it commits
- [Container Topology](https://github.com/xynolog/docs/blob/main/operator/CONTAINER-TOPOLOGY.md) — where it sits in the fleet
- [Authentication](https://github.com/xynolog/docs/blob/main/operator/administration/AUTHENTICATION.md) — the service-account
  and worker-role requirements an issuer must meet
