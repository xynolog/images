# xynolog-dispatcher-jetstream

The dispatcher's job queue on NATS JetStream: the implementation of
[`xynolog-dispatcher-handlers`](../dispatcher-handlers/README.md)' `JobQueue`
that the service runs.

**Not published.** It is a crate of this workspace, built into the
[dispatcher](../../../dispatcher/README.md), whose binary alone names it.
Nothing of the broker leaves it:
[`check-broker-boundary.mjs`](../../../scripts/check-broker-boundary.mjs)
holds that, of the dispatcher's code, only `src/lib.rs` here names the NATS
client.

It keeps a job in two places:

- **A key-value bucket** holds the record of every job. Each change is
  written only if nothing wrote in between, which is what makes a claim
  atomic.
- **A work-queue stream** delivers jobs to the dispatcher. A delivered message
  is the dispatcher's lease on its job, and is delivered again when the
  dispatcher that held it stops.

Their names and settings are Protocol's
[`jobs/storage.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/jobs/storage.ml),
as the SDK states it.

| Module | What it holds |
|---|---|
| the crate itself | `JetStreamQueue`, made by `connect` from its `Settings`, with the leases, the sweep and retention |
| `announcing` (private) | What is yet to be announced of each job, and when its lease can be settled |
| `reports` (private) | The progress reports that came sooner than the queue writes them |

The tests here ask no broker: they are of the two private modules, and of
what the queue makes of a stored record and of a broker's answer. The queue on
a real broker is held by the
[dispatcher's conformance suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/dispatcher/README.md).
