# Bus logging

Protocol-level visibility into every bus and content event that crosses
a transport boundary, in either direction. Each event is logged as a
single line in a grep-friendly format, the same in every process:

```
[bus EMIT] <channel> scope=<resource> cid=<first8> trace=<first8> <payload>
[bus RECV] <channel> scope=<resource> cid=<first8> trace=<first8> <payload>
[bus SSE] <channel> scope=<resource> cid=<first8> trace=<first8> <payload>
[bus PUT] content trace=<first8> <payload>
[bus GET] content trace=<first8> <payload>
```

`scope=`, `cid=` and `trace=` are each written only where there is one:
a frame that is about no resource has no `scope=`, and one that answers
no request has no `cid=`.

The `trace=` suffix is present only when an OTel SDK is initialized in
the process and a span is active when the line is emitted (Tier 2, the
traces of [Observability](https://github.com/xynolog/docs/blob/main/operator/administration/OBSERVABILITY.md)). It's the
first 8 hex of the W3C trace-id, so it correlates the grep timeline
with the span tree in any APM UI.

No line holds a credential. Every bus log writes the value of a member
whose whole name is one a credential goes by (`token`, `password`,
`apiKey` and the rest of a short list) as `[withheld]`, wherever in a
payload the member is; everything else of a payload is written as it is.
The list and the rule are one table,
[`protocol/specs/src/bus/log-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/bus/log_cases.ml),
which every bus log runs.

Cost when disabled: a single truthy check, zero allocations.

This is **Tier 1 of the three-tier observability stack** —
correlation-ID discipline at the transport contract layer. Tier 2
(OpenTelemetry spans) and Tier 3 (metrics + log correlation) reuse the
same choke points;
[`@xynolog/observability`](https://github.com/xynolog/sdk/blob/main/typescript/observability/README.md)
lists the three.

## Choke points

Instrumentation lives at `ITransport` and `IContentTransport` — the
transport contract layer — not at any single implementation. Every
event flows through one of these.

[EVENT-BUS.md § Wire format: the bus log](https://github.com/xynolog/protocol/blob/main/contract/EVENT-BUS.md#wire-format-the-bus-log)
lists the operations, the site that writes each, and what its line says.

`ActorStateUnit` and namespace methods (`client.mark.delegate`, etc.) are
**not** choke points. Namespace methods ride on top of the transport;
their traffic shows up as the transport calls they make.

## Enable

### A process (a service, a client, this suite)

Process-env toggle, set to any value that is not empty and read once (in
Node at module load, in Rust and Python when the first line would be
written):

```bash
XYNOLOG_BUS_LOG=1 <command>
```

The lines go to stderr, whatever the process is written in.

The gateway runs in a container, so the variable has to reach the
container — and the launcher passes a container only the variables its
config references, so `XYNOLOG_BUS_LOG=1 xynolog start` does not. The
launcher has no option to set it.

### A page

Run-time toggle, in the console of a page that uses the SDK:

```js
window.__XYNOLOG_BUS_LOG__ = true;
```

The lines go to that console, at its debug level. Clears on refresh.

## A typical full-trace timeline

With the log on in a client and in the gateway, reading a resource produces a
contiguous timeline:

```
[client]   [bus EMIT] browse:resource-requested cid=a89a670a {resourceId, ...}
[gateway]  [bus EMIT] browse:resource-requested cid=a89a670a {resourceId, _userId, ...}
[gateway]  [bus SSE]  browse:resource-result    cid=a89a670a {response}
[client]   [bus RECV] browse:resource-result    cid=a89a670a {response}
```

A worker generation that uploads new content adds a content line; the
gateway writes none for an upload:

```
[worker]  [bus PUT]  content {name, format, storageUri, sizeBytes}
```

Failure modes — each obvious from a missing line:

| Missing line   | Diagnosis                                                          |
|----------------|--------------------------------------------------------------------|
| Gateway `EMIT` | Client never reached the server (auth, CORS, network).             |
| Gateway `SSE`  | The answering service never emitted a result, or no stream was subscribed to it. |
| Client `RECV`  | Gateway wrote to the SSE stream but bytes never parsed client-side.|

## In this suite

The suite's clients run in Node, so the environment switches their log on.
`make e2e` passes the variable to the suite's container:

```sh
XYNOLOG_BUS_LOG=1 make e2e
```

A run of your own passes it with `-e XYNOLOG_BUS_LOG=1`. The lines a test
writes are in the terminal as it runs, and in its report under `stderr`.

They are there to be read when a test fails. A spec asserts on what the SDK
gives it, and on what the knowledge base holds when another session reads it
([writing.md](writing.md)).
