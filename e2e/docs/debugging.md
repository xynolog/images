# Debugging failures

## Fastest inner loop

In order:

1. **Run just that test with the bus log**: `XYNOLOG_BUS_LOG=1`, and
   `-g '<title>' --repeat-each 3`. Three runs tells you flaky vs.
   deterministic. See [running.md](running.md) and
   [bus-logging.md](bus-logging.md).
2. **Tail gateway logs during the run**: `container logs --follow xynolog-<kb>-gateway`
   (`<kb>` is the knowledge base's did:web domain made safe for a name:
   [the launcher's names](https://github.com/xynolog/docs/blob/main/operator/services/OVERVIEW.md#the-launchers-names)).
   If the event never reaches the gateway, it's a client-side
   emit/subscribe problem; if the gateway logs the emit but no
   response comes back through SSE, it's a result-channel or SSE
   wiring problem.
3. **Open the report**: `npm run show-report`.
4. **Read what the services did meanwhile**: the spans attached to the
   report, and each container's log cut to the test's time window. Both are
   described in [jaeger.md](jaeger.md).
5. **Write a throwaway diagnostic spec** — see
   [below](#diagnostic-specs).

**Instrument, don't speculate.** Add a logger call to
the product code, rebuild + restart the relevant container, re-run the
test. That's usually faster than 20 minutes
of reasoning about what *should* happen.

## Show the HTML report

```sh
npm run show-report
```

Each failed test has:

- The exact step that threw, and how long each step before it took.
- What the test wrote, under `stderr`: the wire log, when it was on.
- The [Jaeger evidence](jaeger.md#attached-artifacts), when its spec takes
  `test` from `fixtures/test.ts`.
- A trace (`trace.zip`) and a screenshot of each sign-in. They are worth
  opening when a test fails in setting up `client` or `otherClient`: they show
  what the issuer's login page said.

## <a name="diagnostic-specs"></a>Diagnostic specs

When a real test fails and you suspect the **test's own setup** is
wrong — not the product — write a diagnostic spec with the minimum
flow and no assertions:

```ts
// specs/XX-diag.spec.ts  — delete when done
import { PHOTOSYNTHESIS, uploadCopy } from '../fixtures/documents';
import { test } from '../fixtures/test';

test('diag', async ({ client }) => {
  test.setTimeout(120_000);
  const resourceId = await uploadCopy(client, PHOTOSYNTHESIS);
  client.wire.frames('mark:added', resourceId).subscribe(console.log);
  await client.mark
    .delegate(resourceId, { motivation: 'linking', entityTypes: ['Concept'] })
    .run(console.log);
});
```

If the diagnostic succeeds where the real test fails, the delta
between them *is* the bug — usually a too-tight assertion, or a read of
something that is only true a little later
([writing.md](writing.md#wait-for-things-not-for-time)).

Delete the diagnostic as soon as you know.

## Tailing gateway logs during a test

```sh
container logs --follow xynolog-<kb>-gateway
```

Useful columns in the JSONL log lines:

- `"component":"bus"` — every emit goes through `/bus/emit` and logs
  a line. Absent ⇒ the client didn't reach the gateway.
- `"correlationId"` — match with the `cid=...` in the client's bus
  log to trace one request end-to-end.
- `"message":"Incoming request"` / `"Outgoing response"` — HTTP-level
  entries.
