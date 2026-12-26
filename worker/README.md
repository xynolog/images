# xynolog-worker

[![codecov](https://codecov.io/gh/xynolog/images/graph/badge.svg?component=image-worker)](https://app.codecov.io/gh/xynolog/images/components)

**The worker claims queued jobs and runs them against a model**: the detection passes, the
generation and the other long-running work that a request cannot wait on. It is a Rust
service, answers for its health on port 24100, and is started by the
[launcher](https://github.com/xynolog/cli/blob/main/README.md) (`xynolog start`) as a shared service: one worker
serves every knowledge base on its list at once, each apart from the others.

| | |
| --- | --- |
| Image | `ghcr.io/xynolog/xynolog-worker` |
| Port | 24100 (`/health`, and nothing else) |
| Command | `/usr/local/bin/xynolog-worker --config /etc/xynolog/worker.json` |
| Code | Rust: [src](src) and its crate [jobs](jobs) in this directory, and its crate [typst](../packages/rust/typst/README.md) |
| Specification | [protocol/contract/WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md) |
| Judged by | [protocol/conformance/ocaml/worker_service](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/worker_service/README.md) |
| Published | to no package index: the image only |

What the worker does is written rule by rule in
[WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md), and the
[worker-service conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/worker_service/README.md) holds an
implementation to each rule. This page is the image, and how it is run.

## What it does

It runs a job by its `jobType`. A `mark` job is a highlighting, commenting, assessing,
linking or tagging pass over a resource, as its motivation names; a `yield` job makes a
resource, by generation. For each, it claims the job, asks its model, commits what the answer
gives, and reports where the job stands.

A `mark` job reads its resource first. A generation doesn't: its model is told of the source by
the context in the job. Once the new resource is made, it reads what its citations need: the
annotations they cite, so that each citation leads to the passage its annotation marks, and a
PDF's text.

## What it talks to

At each knowledge base its document names:

- **The issuer**, to sign in as its account there.
- **The bus**, through that knowledge base's gateway. SSE in, for `job:queued`, for
  `job:cancel-requested`, for `job:limits-requested`, and for the replies to what it asks.
  `POST /bus/emit` out, for claims, a job's lifecycle, the annotations it commits, its
  engines' limits, and the resource and the annotations a job reads.
- **The [gateway](../gateway/README.md)**, for a resource's bytes (`GET /resources/{id}`), a
  PDF's text (`GET /resources/{id}/anchored-text`), and the documents it generates
  (`POST /resources`). The gateway is the only address of the knowledge base it holds.

And **an inference provider** for each engine, for its model.

**It pulls.** At every moment it becomes idle (start, settle, a matching `job:queued` while
parked, reconnect) it asks the [dispatcher](../dispatcher/README.md) for the next job among
those it claims, and parks when told nothing is pending. `job:queued` is a wake-up with no
memory, not a reservation. Claims are atomic, so several workers can run against one queue
without coordination.

## An agent at each knowledge base, an engine for each provider and model

The worker is **an agent at each knowledge base** of its document: there, the account its
entry's `identity` names at that knowledge base's issuer, signed in once. The token the issuer
grants is its bearer at that gateway, and the DID the gateway names it by
(`GET /api/users/me`) is what that bus stamps on every event it emits. Each knowledge base has
its own sign-in, stream, claims and limits, and none waits on another.

At each it runs **one engine for each entry of that knowledge base's `engines`**: a provider
and a model, and the jobs it does with that engine there. The engines of one knowledge base
work at once, over the agent's one stream there, and each holds one job at a time. Two
knowledge bases that name one engine share its provider's client.

An engine is no part of who the agent is. It is what the agent does a job with, which the
worker states as the job's `instrument`: the engine's model and provider, the temperature where
the requests to the model carry one, and, of a generation, the length asked for in tokens. It
is stated as the job starts, with each batch of annotations, with the document uploaded, and as
its work is completed or fails. A job failed because the worker stops, because its work at the
knowledge base ends, or because its params are not its type's states none. Who did the job is
the agent whose token each of those is sent under. An annotation the worker sends names neither
the agent nor the engine: the knowledge base sets its `generator` as it records it, and shows
on it the `instrument` its commit stated.

What the agent is called at a knowledge base is that issuer's to say: it is the `name` in the
agent's token, which the gateway passes on to the record when the agent first claims, and
readers name the agent from it, as they name a person. The worker says no name.

At each knowledge base, once it has signed in, it first asks which knowledge base it is
(`browse:kb-requested`), as every Xynolog service does: on a stream that names nothing the agent
answers, and again while the Archivist is not there to answer. It goes on only at the domain its
entry names. Then it opens its own stream there, and its engines claim.

## One knowledge base's trouble is its own

Each knowledge base is `starting`, `working` or `refused`, and what happens at one happens
there alone.

- **Refused**: its issuer refuses the sign-in, or its gateway refuses to name the agent, with
  an answer the SDK does not try again; it answers `browse:kb-requested` with another domain,
  or with `browse:kb-failed`; or a claim there is refused as `unauthorized`, because the grant
  is gone. It is said once in the log (`Knowledge base refused the worker`, at `error`), its
  stream is closed, and it stays refused until the service is started again.
- **Trouble**: a sign-in that gets no answer, or one the SDK would try again; no answer to
  `browse:kb-requested` in time, or none for as long as it is asked again; its stream closed
  for good; a held job that stalls. Its work
  ends, failing a job still held there, and it is started again, signed in afresh, after the
  SDK's `reconnectMs`, twice that each further time up to `maxReconnectMs`
  (`Knowledge base in trouble — starting it again`, at `warn`, with `waitMs`). A stream that
  drops is not trouble: the SDK opens it again by itself.

When every knowledge base has refused it, the service exits with status 1. If none was ever
confirmed it says so on stderr as it says every refusal to start; if one was, its log has
said each refusal already.

## Nothing wedges, nothing restarts from zero

Each call to the model is given **ten minutes**. A `mark` job reports where it stands every
fifteen seconds while the model finds passages in its text, and any job does while a commit waits
for the record. A held job that stalls starts its knowledge base again, loudly; and a running job
nothing has touched for long enough is recovered by the dispatcher's sweep
([JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md#periodic-work)).

A text is asked about in pieces sized from the model's limits. A piece whose answer cannot
be used for its size is **asked again in halves** before it is allowed to fail the job.

When a job does fail, the service classes the failure:

- **deterministic**, when an identical retry cannot succeed: not retried;
- **`withheld`**, when the provider withheld its answer (a refusal, a content filter): not
  retried, and read as the provider's choice, not as the job breaking;
- **transient**: retried, and the retry **resumes from the checkpoint** the failed attempt
  left, paying only for what is left.

## What it reports

With `OTEL_EXPORTER_OTLP_ENDPOINT` set it exports, as `xynolog-worker`, the rows
[`protocol/specs/src/service-telemetry/telemetry.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/service_telemetry/telemetry.ml)
lists for the worker: a span and an outcome for every job, every generation, and every
detection call with its items, tokens and anchoring outcomes (the `xynolog.detection.*`
metrics), so a run's cost, yield and precision can be queried. Its own spans and metrics
name, as `xynolog.kb`, the knowledge base whose job it was; what a provider's driver
counts of a generation (`xynolog.inference.*`) names none.
See [Observability](https://github.com/xynolog/docs/blob/main/operator/administration/OBSERVABILITY.md) for the full
inventory and where the metrics flow.

## Configuration

A JSON document, named by `--config` (the image passes `/etc/xynolog/worker.json`), whose
schema is [`WorkerConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/worker/worker_config.ml). The worker
defaults nothing in it.

| Member | |
| --- | --- |
| `knowledgeBases` | the knowledge bases it serves, at least one, no two of one `domain`; each as below |
| `knowledgeBases[k].domain` | the domain that knowledge base says it is |
| `knowledgeBases[k].gatewayUrl` | its gateway's URL |
| `knowledgeBases[k].identity.issuer`, `.clientId` | the issuer its account there signs in at, and the client that account is |
| `knowledgeBases[k].engines` | its engines: each a provider and a model, the jobs it claims with it there, the provider's address, and the variable holding its key |
| `modelCatalogue` | the path of the model catalogue |
| `port` | the health port |
| `logLevel`, `logFormat` | how it logs |

It reads no configuration of a knowledge base: the launcher resolves the shared WorkerPool
document and the Inference document of each local knowledge base on the worker's list
([Configuration](https://github.com/xynolog/docs/blob/main/operator/administration/CONFIGURATION.md#the-worker)) into this
document for the worker it starts, and a worker started some other way is given the same
document.

Its environment is `XYNOLOG_OIDC_CLIENT_KEY`, the RSA key it proves itself with at every
knowledge base, and each variable its document names, such as `ANTHROPIC_API_KEY`. Each
knowledge base's issuer holds the key's public half on the client that knowledge base's
`identity.clientId` names. No secret is sent: each sign-in carries an assertion signed with the
key. It mounts nothing but the document.

Started without `--config`, with a document that does not validate or that names one domain
twice, without the key, or with a named variable unset, it refuses to start before it dials
anything: one line on stderr that begins `[fatal] ` and says which, and exit status 1. The
[service catalog](https://github.com/xynolog/docs/blob/main/operator/services/OVERVIEW.md) states this beside the other
services.

`GET /health` answers once a knowledge base is confirmed, with a
[`WorkerHealth`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/worker/worker_health.ml):
`{"status": "ok", "knowledgeBases": [...]}`, each knowledge base in the document's order with
its `domain` and `state` (`starting`, `working` or `refused`), and, while it is `working`, the
agent's `did` there and its `engines`. Each engine is its `engine` (`provider` and `model`),
the `jobs` it claims, and what its claims say of themselves: `lastQueuedEventAt`,
`lastClaimAt`, `lastFinishedAt` and `lastActivityAt`, each an instant or `null`, `activeJob`,
`null` or the held job's `jobId`, `type` and `since`, and `jobsCompleted`.

## What the image carries

The binary, at `/usr/local/bin/xynolog-worker`, on Alpine, with `tini` and the shared
`boot.sh` and supervisor. It runs as the user `xynolog`, carries no source and no Node, and
builds, installs or fetches nothing at start. The image also carries the model catalogue, at
`/usr/share/xynolog/model-catalogue.json`, the path the launcher writes into `modelCatalogue`.

**Every provider's driver is in the binary**
([`xynolog-inference-drivers`](../packages/rust/inference-drivers/README.md)), so the image is
not rebuilt to be pointed at another provider. An engine of its document
([`WorkerEngineConfig`](https://github.com/xynolog/protocol/blob/main/definitions/schemas/worker/worker_engine_config.ml))
names one of `anthropic`, `google`, `ollama`, `openai` and `together`. The protocol also names
`llamacpp` and `vllm`, which this worker does not serve: a document that names either is
refused when the service starts. A model of `google`, `openai` or `together` is asked with
what the model catalogue says of it.

**Typst ships in the image** (pinned), at `/usr/local/bin/typst`, so generation can produce
PDFs with real page geometry rather than recovered coordinates. The worker runs it as a
program, and links no library of Typst's.

## Working on it

Its three crates are members of the Rust workspace in
[packages/rust](../packages/rust/README.md):

| Crate | What it is |
| --- | --- |
| `xynolog-worker`, [src](src) | The process: what it is started with, what it refuses to start on, the clients it makes, its agent at each knowledge base, its health |
| `xynolog-worker-jobs`, [jobs](jobs) | What it does of a job: what it asks a model for, the pieces it asks about a text in, what it reads a reply as, and the citations of what it generates |
| `xynolog-typst`, [packages/rust/typst](../packages/rust/typst/README.md) | Its PDFs: the `typst` program, run to compile a source, and to say where each cited claim of it ended |

[`make test-rust`](../Makefile) runs every crate's tests. They ask no model: a job's work, and
what the binary's parts do around it, run over the SDK's doubles, with the dispatcher, the
record and the gateway played by the test; and the process runs against an issuer and a
gateway stood in for over HTTP, at each knowledge base its document names. The typst
crate's tests run the `typst` program, which `make test-rust` takes from the image the
[Dockerfile](Dockerfile) copies it from. The
[worker-service conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/worker_service/README.md)
holds a built worker to
[WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md)
(`make test-service-suites`).

## Building it

From the repository root:

```bash
make worker
```

It is tagged `ghcr.io/xynolog/xynolog-worker:local`. The images it is built from, the Rust
toolchain's and the one it runs on, are arguments of the Dockerfile, each named for its entry in
[`ci-images.json`](../ci-images.json), and the publish workflow takes the same ones
([`scripts/image_arguments.py`](../scripts/image_arguments.py)). The
[Dockerfile](Dockerfile)'s build stages are the gateway's,
the Archivist's, the dispatcher's, the Weaver's and the Librarian's too, and build all six
binaries; its toolchain and recipe stages are the Smelter's as well (`lint:rust-images`). A
built image is held to
[`scripts/check-document-image.sh`](../scripts/check-document-image.sh):
no source and no Node in it, and, with no configuration document mounted, a prompt refusal
that names the document it cannot read.

## Related

- [WORKER-SERVICE.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-SERVICE.md) — what the worker does, rule by rule
- [WORKER-CONTRACT.md](https://github.com/xynolog/protocol/blob/main/contract/WORKER-CONTRACT.md) — the contract every worker keeps
- [JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md) — the job protocol, and the dispatcher's side of it
- [`xynolog-worker` skill](https://github.com/xynolog/docs/blob/main/builder/skills/xynolog-worker/SKILL.md) — building your own job-claim daemon
- [Adding a kind of job](https://github.com/xynolog/docs/blob/main/contributor/ADDING-A-JOB.md) — the path of a new kind of job through the spec, the SDKs, the dispatcher, this service, its suite and its rules
