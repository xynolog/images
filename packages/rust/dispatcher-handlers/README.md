# xynolog-dispatcher-handlers

What the dispatcher answers, and the job queue it keeps jobs in, as a
contract with no broker in it.

**Not published.** It is a crate of this workspace, built into the
[dispatcher](../../../dispatcher/README.md). Its queue is a trait,
`JobQueue`. The one the service runs is
[`xynolog-dispatcher-jetstream`](../dispatcher-jetstream/README.md)'s, which
the dispatcher's binary hands to these handlers.
`scripts/check-dependency-boundaries.sh` holds that this crate links no NATS
client.

| Module | What it holds |
|---|---|
| `handlers` | `Handlers`: the ten `job:*` commands, each frame decoded, acted on through the queue, and answered with the replies it owes |
| `queue` | `JobQueue`: what a queue must provide, whatever holds it. An atomic claim, safe transitions, abandoned work delivered again, announcements, and the periodic work |
| `admission` | What `job:create` checks, in order, the record it admits, and what workers are woken with |
| `transitions` | What each change makes of a job's record, and whether everyone is told of it |
| `checkpoint` | A checkpoint merged into a record: finished units by union, and a cursor replaced only by one that got further |
| `conclusion` | The dispatcher's word that it concluded a job itself |
| `record` | A job's record: how long a queue keeps it, and how a client is given it |
| `clock` | The times a record states, and how long ago one was |

What each of them does is in Protocol's
[JOBS.md](https://github.com/xynolog/protocol/blob/main/contract/JOBS.md).
The tests here are below the bus: what the handlers make of a frame, over a
queue that records what it is asked, a frame a gateway would have refused
among them, and what each change writes over a job's record.
