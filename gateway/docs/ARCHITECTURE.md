# Gateway Architecture

How the gateway is put together. What it serves is the spec's
([protocol/specs/src/openapi.json](https://github.com/xynolog/protocol/blob/main/definitions/gateway/openapi.ml)); this is the code
that serves it.

## The crates it is built from

The gateway is a member of the repository's Rust workspace
([Cargo.toml](../../packages/rust/Cargo.toml)), and is built from these of its crates:

| Crate | Directory | What the gateway takes from it |
|---|---|---|
| `xynolog-gateway` | `gateway` | Everything particular to the gateway: the routes, the ledger, the signal plane, token minting, principals and limits |
| `xynolog-core` | [packages/rust/core](../../packages/rust/core) | What every Rust service shares and no client needs: the embedded spec, reading the configuration document, and (its `nats` feature) reaching the broker |
| `xynolog` | [Rust SDK](https://github.com/xynolog/sdk/tree/main/rust/sdk) | What a client needs too: the protocol's types, generated from the spec, which type every body the gateway reads and writes; naming the knowledge base and its principals; the realm's roles; and the bus log |
| `xynolog-telemetry` | [Rust SDK](https://github.com/xynolog/sdk/tree/main/rust/telemetry) | Its spans' making and the trace context they travel in: a caller's trace continued, and the gateway's own carried on what it sends |
| `xynolog-http-service` | [packages/rust/http-service](../../packages/rust/http-service) | Connections a service can close from its side, the bearer credential, and the verifier of the trusted issuer's tokens |
| `xynolog-service-account` | [packages/rust/service-account](../../packages/rust/service-account) | Its service account, read from the environment |
| `xynolog-logging` | [packages/rust/logging](../../packages/rust/logging) | Its log lines, on stdout, at the level and in the format its document names ([LOGGING.md](LOGGING.md)) |
| `xynolog-observability` | [packages/rust/observability](../../packages/rust/observability) | What exports that telemetry, and the process's readings of itself |
| `xynolog-http-transport` | [Rust SDK](https://github.com/xynolog/sdk/tree/main/rust/http-transport) | Signing in as a service account, to reach the Archivist |

## Built against the spec

The spec is compiled into the binary. The SDK, at the commit
`upstream.lock.json` pins, holds the text of each document bundled from
`protocol/specs/src` (`xynolog::schema_texts`): the protocol's OpenAPI
document, the Archivist's, and the component schemas as JSON Schema draft 7
(OpenAPI 3.0's `nullable` made a type). Every schema's Rust type, the
configuration documents among them, is the SDK's (`xynolog::types`). The
binary embeds those three documents, and takes each bus channel's facts, the
schema its payload is validated against among them, from the SDK
(`xynolog::channels::CHANNEL_FACTS`).
`xynolog_core::spec` reads them: validators by schema name, each channel's
schema, and which channels are replies and which write; the registry's
operations are the SDK's (`xynolog::bus::operation`). Its tests compile every
schema, so a malformed spec fails
`make test-rust`, never a boot or a request. [src/limits.rs](../src/limits.rs) reads what the
gateway alone enforces: the limits (`x-xynolog-limits`, `maxItems`), and, for
an operation that takes JSON, its body's schema and `maxBodyBytes`, which
[src/http.rs](../src/http.rs)'s `json_body` holds a body to: one its
Content-Length already puts over the limit is refused with 413 unread, and one
without a length once it passes the limit.

## Boot

[src/app.rs](../src/app.rs), in order, refusing rather than degrading at each
step — the process exits non-zero, saying what is missing and never a secret:

1. **The document** — the JSON file `--config` names
   (`/etc/xynolog/gateway.json` in the image), held to `GatewayConfig`
   ([src/config.rs](../src/config.rs), reading with `xynolog_core::config`); its
   first fault is named by the way to its member.
2. **The key ring** (`JWT_SECRET`) and **the service account**
   (`XYNOLOG_OIDC_CLIENT_ID`, `XYNOLOG_OIDC_CLIENT_SECRET`).
3. **Logging and telemetry**, as the document and the environment say.
4. **The Archivist's operations it calls** must be in the Archivist's spec.
5. **The signal plane** — `in-process`, or NATS with the credentials the
   document names — composed with the ledger, whose shared tables must open
   (under NATS, a broker with JetStream), and its standing subscription,
   which is made only once the broker has confirmed it: nothing is served
   before a frame could be missed. Bounded at ten seconds.
6. **The route table** must be exactly the spec's operations
   ([src/routes/mod.rs](../src/routes/mod.rs)): a route the spec does not
   declare, or a declared operation nothing serves, stops the process.
7. **Listen** on `0.0.0.0:<port>`, on its own accept loop
   ([serve.rs](../../packages/rust/http-service/src/serve.rs)), which lets a stream close its connection
   from the gateway's side.

`SIGTERM` and `SIGINT` stop accepting connections, flush the plane under the
same bound — frames already written reach the broker — export what telemetry is
buffered, and exit 0.

## Serving

Every response goes through the edge (`edge` in http.rs): CORS for any origin
and never credentials, the security headers, an `X-Request-ID`, and a log line
each way. Every error is an `ErrorResponse`. Handlers:

| File | Routes |
|---|---|
| [routes/meta.rs](../src/routes/meta.rs) | `GET /api/health`, `GET /`, `GET /api/openapi.json`, `GET /.well-known/oauth-protected-resource`, `GET /api/status`, `GET /api/users/me` |
| [routes/tokens.rs](../src/routes/tokens.rs) | `POST /api/tokens/media` |
| [routes/content.rs](../src/routes/content.rs) | `POST /resources`, `POST /resources/{id}/representations`, `GET /resources/{id}`, `GET /api/resources/{id}`, `GET /resources/{id}/jsonld`, `GET /resources/{id}/annotations`, `GET /resources/{id}/anchored-text`, `PUT /conversations/{conversationId}/turns/{turnId}`, `POST /given-texts`, `GET /conversations/{conversationId}`, `GET /conversations/{conversationId}/runs/{runId}` |
| [routes/bus.rs](../src/routes/bus.rs) | `POST /bus/emit` |
| [routes/stream.rs](../src/routes/stream.rs) | `POST /bus/subscribe` |

Authentication is per route: [AUTHENTICATION.md](AUTHENTICATION.md).

## TLS

**In.** The gateway serves plain HTTP/1.1 on its port and terminates no TLS.
That is done in front of it, by whatever routes clients to it
([Deployment](https://github.com/xynolog/docs/blob/main/operator/administration/DEPLOYMENT.md), *Ingress
and TLS*). Its credentials are bearer tokens, so a gateway reached from beyond
its own host with no TLS in front gives them to the network. It sends
`Strict-Transport-Security` on every response, which a browser honours only on
a response that came over HTTPS; nothing in the gateway knows whether one did.

**Out.** The connections the gateway makes use rustls with the `ring` provider,
which `main` installs before anything else ([src/app.rs](../src/app.rs)). The
crates it is built from turn on no TLS of their own, so the application does.
The issuer is reached at `identity.issuer`, as its scheme says: `https` in a
deployment. The broker's connection is encrypted when `signal.servers` names it
`tls://`, or the broker requires it. The Archivist is reached over plain HTTP,
on the private network the two share.

## The signal plane

[src/signal/](../src/signal) is the hub's fan-out behind one interface
(`SignalPlane`), implemented twice: [in_process.rs](../src/signal/in_process.rs),
where the fabric is the process and the count of subscribers at dispatch is
exact; and [nats.rs](../src/signal/nats.rs), where frames ride core subjects
and are never stored, and the shared tables are JetStream key-value buckets.
The plane moves frames and never reads one: `scope` is the one routing fact it
interprets, and a frame's `meta` — its correlation id, its trace — is carried
verbatim. Under a broker outage an emit is refused with 503, never accepted and
lost; the client reconnects on its own.

**Where the interface stands.** It is the boundary to the broker, and it is
held: `scripts/check-broker-boundary.mjs`, which CI runs, fails when the `async_nats` crate is named
outside `nats.rs`, the dispatcher's JetStream queue (whose `JobQueue` interface
is the same boundary on its side) and `xynolog-core`'s broker helpers; when the
NATS plane is named outside `app.rs` (where the plane is chosen); or when any
TypeScript imports a NATS client. The subjects, the bucket names and the round trip
that confirms a subscription are private to `nats.rs`. Another broker would take an implementation of
`SignalPlane` and `SharedTable` meeting the contract in
[signal/mod.rs](../src/signal/mod.rs) — delivery at most once, in order per
channel and scope; tables with an atomic insert-if-absent, a compare-and-swap, a TTL per table, and
a watch that delivers what is present and then everything after, with no gap; a
subscription that resolves only once the fabric holds it; a flush that resolves
once the fabric has processed everything sent before it —
and, around it, a `JobQueue` for the dispatcher, a `signal.type` in
GatewayConfig, the launcher's container and config, and a plane in the
conformance suite's harness. It is done when the whole suite passes on that
plane. No second broker is planned; the in-process plane is the interface's
second implementation.

Who may emit a channel is Protocol's: the bus registry's `mayEmit`, which the
Rust SDK states among each channel's facts (`CHANNEL_FACTS`'s `may_emit`).
Before an emit's payload is read,
[routes/bus.rs](../src/routes/bus.rs) refuses it 403 by a principal whose token
does not carry the channel's role, and 400 on a channel no principal emits
through the gateway. The gateway's own publishes go to the plane directly and
are not emits.

Entitlement is gateway policy, above the plane, in the **ledger**
([src/ledger.rs](../src/ledger.rs)): an emit on a request claims its
correlation id for (client, principal) in a table every replica shares, before
it is published; a reply reaches only the claim's owner, and a replica that has
not seen a claim yet reads the table rather than refusing the reply; the first
reply to each claim is retained for `replyRetentionSeconds` for recovery from
any replica. A claim whose request could not be published is let go with the
503, so the attempt after it may claim the id again.
[src/composition.rs](../src/composition.rs) opens the ledger over
the plane and holds its standing tap — one subscription over every reply
channel for the life of the process.

An emit's `Idempotency-Key` is held in `emit_keys`, a table every replica
shares ([src/emit_keys.rs](../src/emit_keys.rs)), keyed by a hash of the
principal's DID and the key. Before an emit is carried out its entry is
created in hand, with a lease of `emitTimeoutMs`; once its outcome is one
another attempt would get again (a 2xx, or a 4xx other than 401, 403 and 429) the
outcome is held there for `idempotencySeconds`, written only over the attempt's
own entry in hand, and any other outcome deletes the entry. A repeat with the
same body, its fields in any order, is answered with the held status and body;
one with another body is refused 422; one that arrives while the entry is in
hand waits for it, and takes it over once its lease has run out. Once an
attempt holds its entry, the emit and the settling of its key run as a task of
their own, to their end even when the client goes away, so a resend is never
carried out a second time because the first was cut short. An entry the
broker could not read or write is a 503.

## The stream

`POST /bus/subscribe` ([routes/stream.rs](../src/routes/stream.rs)) subscribes
first, and answers once the signal plane holds the subscription: a client sends
its requests as soon as it is answered, and their replies reach it. A
subscription the plane refuses is a 500. The stream then replays each
watermarked scope's events from the Archivist and the replies named in
`pendingReplies`, buffering live frames meanwhile, and only then drains the
buffer and goes live, with a ping every `heartbeatSeconds`. Its frames wait in
a queue the response body drains; the bytes not yet taken are what
`pendingWriteBytes` bounds. Past it, or past `replayBufferEvents` during a
replay, the connection is closed from the gateway's side and its queue freed.
Opening and closing are presence: `session:joined`, `session:left`.

## Limits

What one principal may take and what one process can hold
([TRANSPORT-HTTP.md § Limits](https://github.com/xynolog/protocol/blob/main/contract/TRANSPORT-HTTP.md#limits)).
Nothing here asks whether a principal is a person or an agent: a limit's
coefficient comes from the principal's roles ([src/limits.rs](../src/limits.rs)
`PrincipalLimit`) — the baseline when it holds none the limit names, and
unlimited for `xynolog-service` and `xynolog-worker`.

- **Emits** ([src/rates.rs](../src/rates.rs)): a token bucket per DID in this
  process, checked before the body is read and before any correlation claim, so
  a refused emit claims nothing and its retry is no conflict.
- **Streams** ([src/stream_counts.rs](../src/stream_counts.rs)): each stream a
  limited principal holds is a lease in `streams_held`, a table every replica
  shares; its connection renews it each heartbeat and deletes it at teardown,
  and a lease its replica stopped renewing lapses two heartbeats later. Each
  replica counts against its projection, so near the limit two replicas may
  each admit one more.
- **Capacity** (GatewayConfig `capacity`): the bytes queued for every stream
  together — at the budget a new stream is refused 503 before it subscribes —
  and the connections the accept loop holds; one past them is closed
  unanswered.

Every refusal names its limit in `code`, carries `Retry-After`, and counts in
`xynolog.gateway.refused`.

## Calls to the Archivist

The Archivist holds the knowledge base's bytes and event log;
[src/archivist.rs](../src/archivist.rs) is how the gateway reaches it, as itself
— its service account's token (`xynolog_http_transport::service_account`), from the issuer's
client-credentials grant, kept until shortly before it expires:

| Client calls the gateway | The gateway calls the Archivist |
|---|---|
| `POST /resources` | `POST /resources`, the multipart body streamed unchanged, naming the caller in `Xynolog-Principal` and `Xynolog-Roles`, with the upload's `Idempotency-Key`; the Archivist's 422 comes back as `unprocessable`, and its 409, for a file whose place is taken, as a 409 with the Archivist's message and no `code` |
| `POST /resources/{id}/representations` | the same path, in the same way |
| `GET /resources/{id}`, `GET /api/resources/{id}` | `GET /resources/{id}/content`, with the client's `checksum`, `Range` and `If-Range` when it sends them; the 200, 206 or 416 is streamed back unchanged |
| `GET /resources/{id}/jsonld` | `GET /resources/{id}/jsonld` |
| `GET /resources/{id}/annotations` | `GET /resources/{id}/annotations`, streamed back unread |
| `GET /resources/{id}/anchored-text` | `GET /resources/{id}/anchored-text`, streamed back unread |
| `PUT /conversations/{conversationId}/turns/{turnId}`, `POST /given-texts` | the same path, the multipart body streamed unchanged, naming the caller in `Xynolog-Principal`; neither takes an `Idempotency-Key`, and the Archivist's 409, for a turn the conversation cannot take, comes back with its message |
| `GET /conversations/{conversationId}`, `GET /conversations/{conversationId}/runs/{runId}` | the same path, streamed back unread; the Archivist's 404 says whether it is the conversation or the run that is not there |
| `POST /bus/subscribe` with a watermark | `GET /events/resources/{resourceId}?fromSequence=N`, held to `ArchivistEventsResponse`, an answer at a time until the stream's `lastSequence` |

The gateway waits for the Archivist as the Archivist's document states (its
`x-xynolog-limits`): `connectSeconds` for a connection, and `readSeconds` for
each part of an answer. A read's answer begins within `connectSeconds` and
`readSeconds` together of the read's first send, its retry included, and each
next part of one that streams within `readSeconds` of being asked for. No
bound is put on a whole answer, nor on sending an upload: an upload's answer
begins within `readSeconds` of its last byte. A call whose wait runs out has
failed, as one that got no answer has; an answer already streaming back to the
client when it stops ends that response unfinished. The waits nest:
`readSeconds` is longer than the Archivist holds a read of anchored text for
the Smelter, and `connectSeconds` and `readSeconds` together are shorter than
a client's `httpRequestTimeoutMs`, so the gateway has answered a read the
Archivist did not before its client stops waiting. Protocol's compiler holds
the order.

Reads and uploads go on clients of their own. A read (`GET`) that gets no
answer — its connection was refused, or broke or closed before a response came
back, as a pooled connection the Archivist closes just as the read is written
to it does — is sent once more, at once: reqwest's own retry, on the reads
client. A read whose connection was not taken within `connectSeconds` is not
sent again: the Archivist cannot be reached, and a second attempt would only
wait as long again. Nor is a read whose answer did not begin in time: that
wait counts from the first send, the retry inside it. An answer is never asked
again, whatever its status, and an upload is never sent again: the uploads
client retries nothing, and an upload's body is streamed, which cannot be sent
twice. When a read's second attempt gets no answer either, or its answer does
not begin in time, a content route answers as the `content-store-unavailable`
row of [gateway/messages.ml](https://github.com/xynolog/protocol/blob/main/definitions/tables/gateway/messages.ml)
states, as it does an upload that got none, and a replay sends the stream a
`bus:resume-gap` with reason `query-error` for that scope alone. The service
account's token is asked of the issuer on another client, which retries
nothing.

Everything else the Archivist answers, it answers over the bus the gateway
relays. The gateway makes no bus request of its own.

## Telemetry

`xynolog_observability::telemetry` exports over OTLP/HTTP (protobuf) the spans and
metrics [protocol/specs/src/service-telemetry/telemetry.json](https://github.com/xynolog/protocol/blob/main/definitions/tables/service_telemetry/telemetry.ml)
lists for the gateway, and nothing else, under the resource the table lists for
it: its name, its version and `xynolog.kb`, the DID of the knowledge base its
document's `kb` names. They are the process's own readings, the gateway's
instruments ([src/metrics.rs](../src/metrics.rs)) made on its meter, and the spans the
routes state over `xynolog_telemetry`, which reports to what it registered. It reads
its variables itself and configures the SDK from them; nothing lets a library
read the environment on its own behalf.

## Related Documentation

- [Container Topology](https://github.com/xynolog/docs/blob/main/operator/CONTAINER-TOPOLOGY.md) - what runs where
- [Dispatcher](../../dispatcher/README.md) - the job queue, which the gateway only relays
- [AUTHENTICATION.md](AUTHENTICATION.md) - the identity plane
- [TESTING.md](TESTING.md) - what checks the gateway
