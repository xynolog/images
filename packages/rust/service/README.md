# xynolog-service

What a Rust service of a knowledge base does beside the Archivist: follow
the record, work in lanes, read the catalog, confirm which knowledge base it
serves, connect to what it cannot start without, read the Archivist's own
surface, answer for its health, and stop when it is told to.

**Not published.** It is a crate of this workspace, built into the Rust
services that work beside the Archivist. To use Xynolog from Rust, the crate
you want is [`xynolog`](https://github.com/xynolog/sdk/tree/main/rust/sdk).
Its Python twin, which the Python services are built on, is
[`shared/python/service`](../../../shared/python/service/README.md); each
module of both answers as that module there does, and its tests are that
module's tests.

| Module | What it is |
|---|---|
| `follower` | `Follower`: a projection kept by following the record by position, a cursor for each log it follows (`Cursors`), each log's events taken in turn, the record swept again after a drop, and a sweep repeated while the record goes unread. The record is a `Record`, what keeps the projection a `Projection`. The cases it answers are Protocol's `follower/follow-cases.json`. |
| `lanes` | `Lanes`: work done one at a time for each key, the keys' lanes side by side, and work that runs alone once every lane is still. |
| `catalog` | `resources`: every resource of the catalog, read over the bus a page at a time, asked again while the Archivist does not answer yet. |
| `knowledge_base` | `confirmed`: whether the knowledge base the service is configured for is the one that answers, asked over the bus; and `log_confirmed`, the line it writes when it is. |
| `connect` | `connected`: what the service cannot start without, waited for a minute and no longer. |
| `content` | `Content`, a resource's bytes and their content type, and `ContentReads`, what reads them. |
| `archivist` | `Archivist`: a resource's bytes, its annotations (`AnnotationReads`) and the record by position, read from the Archivist's own surface as the service's own account (`Authorizes`; the SDK's `ServiceToken` is one). It is a `Record`. |
| `health` | `bind_health`: the service's `GET /health`, its port taken first and answered once told to serve, what it says asked afresh for each request. |
| `stream` | `naming`: a stream at the gateway, as the service's agent, that names the channels it is handed. |
| `stopping` | `told_to_stop`: a token cancelled once the process gets SIGTERM or SIGINT. |
| `testing` | What a service's boot tests run it with, behind the `testing` feature: the service as a process, and its issuer, its gateway, its knowledge base and its store stood in for over HTTP. No binary turns it on. |

The timings and the one name it restates from its Python twin, which no
table of Protocol owns, are held to the twin's by a census
(`src/python_census.rs`) that reads them from the Python source. It goes
when the Python twin does.

It names no driver's crate and no vendor's (NATS's, Qdrant's, PDFium's):
[`check-dependency-boundaries.sh`](../scripts/check-dependency-boundaries.sh)
refuses one in its dependencies.
