# Jaeger evidence

Companion to [`bus-logging.md`](bus-logging.md). Where that log is a
grep-friendly line for each event that crosses the wire (Tier 1), this is the
**distributed spans** the stack recorded meanwhile, across gateway / worker /
smelter (Tier 2): the suite takes them from Jaeger when a test ends, and
attaches them to its Playwright report.

A failing test's artifact bundle ends up with the cross-process trace
tree alongside its trace.zip — so the developer
can see which service failed, and in what,
without manually fetching from the Jaeger UI.

## How it wires

`test`, from [`fixtures/test.ts`](../fixtures/test.ts), carries it: a spec
that imports it names nothing and changes nothing. When a test ends, the
fixture:

1. Queries Jaeger's `/api/traces` for each configured service over
   the test's time window (with 5s slack on both sides).
2. Attaches the traces, a summary, and convenience trace links
   to the Playwright test report.

A trace doesn't say which test it is of. The suite runs one test at a time, so
a window holds that test's traces, and those of whatever else used the stack
meanwhile.

## Configuration

Three env vars, all optional:

| Variable | Default | Purpose |
|---|---|---|
| `JAEGER_QUERY_URL` | `http://192.168.64.1:16686` | Jaeger UI/Query base URL: the host bridge gateway, which reaches the published port from the Playwright container and from the host alike. |
| `JAEGER_SERVICES` | `xynolog-gateway,xynolog-worker,xynolog-smelter` | Comma-separated services to query. |
| `JAEGER_ATTACH` | `failure` | When to attach evidence — `failure` (default), `always`, or `off`. |

The default `failure` mode means passing tests don't pay the per-test
Jaeger query latency. `always` is useful when designing new tests and
you want to see what spans fire on the happy path; `off` skips the
fixture entirely (e.g. on a developer's laptop without the observability
container running).

## Attached artifacts

On a failing test (or always with `JAEGER_ATTACH=always`):

| Attachment | Contents |
|---|---|
| `jaeger-summary.json` | Test name, status, time window, services queried, and how many traces were found. |
| `jaeger-window-traces.json` | Array of `{ service, traces: JaegerTrace[] }` for every trace in the test's time window across all configured services, with the full span JSON. |
| `jaeger-trace-links.txt` | Newline-separated `${JAEGER_QUERY_URL}/trace/<id>` URLs. Click to open in the Jaeger UI. |

## Companion: container log slices

Apple Container's CLI is host-only and not reachable from inside the
Playwright container, so per-test container logs can't be captured by
a fixture. [`scripts/slice-container-logs.py`](../scripts/slice-container-logs.py)
fills that gap as a host-side post-process: after a Playwright run, it
walks `test-results/`, reads each test's `jaeger-summary.json` for the
`startedAtIso` / `endedAtIso` window, dumps logs from each container,
and writes a `<container>.log` slice into the test's output directory.

```sh
# After `npx playwright test`
python3 e2e/scripts/slice-container-logs.py
```

That writes `xynolog-<kb>-gateway.log`, `xynolog-worker.log`, and
`xynolog-<kb>-smelter.log` (when each has events in the test window) into
every test directory next to the existing Jaeger artifacts. Combined
with the `jaeger-*.json` artifacts, a
failing test's directory ends up with the full cross-process record.

Defaults:

- **Containers**: `gateway,worker,smelter`. A bare product is the one
  container named `xynolog-<product>` (a shared one, such as the
  worker) or `xynolog-<kb>-<product>` (a knowledge base's, where `<kb>`
  is its did:web domain made safe for a name:
  [the launcher's names](https://github.com/xynolog/docs/blob/main/operator/services/OVERVIEW.md#the-launchers-names)).
  With several knowledge bases running, a bare product matches several
  and is skipped. Override
  with `--containers <comma-list>` of products or full names.
- **Filtering**: lines whose JSON `timestamp` is in the test window.
  Lines without a parseable timestamp (boot banners, panic dumps) are
  dropped — pass `--keep-full` to also write the verbatim
  `<container>.full.log` per test.
- **Volume**: dumps the full container log per container once, then
  slices in memory per test. For long-running containers with high
  log volume use `--max-lines N` to cap the dump from the tail.

The script reads `startedAtIso` / `endedAtIso` from each test's
`jaeger-summary.json` (written by [`fixtures/jaeger.ts`](../fixtures/jaeger.ts)),
so it's safe to run multiple times — only the slices change,
the underlying container logs are immutable for the duration of the
container's runtime.

## Limitations

- **The suite's own client exports no spans.** A trace starts where the
  gateway receives the request.
- **The log slicer runs on the host, not inside the test process.**
  Slices appear after the Playwright run, not interleaved with the
  HTML report's per-test attachment list. A failing test's directory
  contains both — Playwright's report + the slicer's `<container>.log`
  files alongside.

## Implementation

- [`fixtures/jaeger.ts`](../fixtures/jaeger.ts) — the queries and the
  attachments.
- [`fixtures/test.ts`](../fixtures/test.ts) — wires them into the
  shared `test` export so every spec that imports it gets them.
- [`scripts/slice-container-logs.py`](../scripts/slice-container-logs.py)
  — the host-side post-process that slices container logs to test
  windows.
