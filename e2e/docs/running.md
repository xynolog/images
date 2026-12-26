# Running tests

## Requirements

- A running gateway with a known user account, reachable from where
  Playwright runs, and the issuer it signs in at.
- The suite installed ([README](../README.md#quick-start)): the SDK's packages
  in `.sdk/`, then `npm ci`.

Bringing the stack up is covered in
[containers.md](containers.md). This doc covers invocation only.

## Environment variables

Tests read three env vars. Two are required (no defaults, on purpose —
we don't want tests to silently use a fallback account); one has a
local-dev default.

| Var | Default | Purpose |
|---|---|---|
| `E2E_EMAIL` | (required) | User to sign in as. |
| `E2E_PASSWORD` | (required) | Password for that user. |
| `E2E_GATEWAY_URL` | `http://localhost:4000` | The gateway of the knowledge base under test. |

`XYNOLOG_BUS_LOG` turns on [the wire log](bus-logging.md), and three more
configure [the Jaeger evidence](jaeger.md#configuration).

The user must exist in the stack's issuer. The stack flow in
[containers.md](containers.md#restarting-the-stack-on-new-images) creates
`admin@example.com` / `password` with `xynolog useradd`.

## Running from a container (recommended on macOS)

The dev stack runs in Apple containers on the `192.168.64.0/24` bridge. What
a person opens listens on the Mac's loopback, which no container reaches; what
the containers dial listens on the **host bridge address, `192.168.64.1`**,
which is stable across restarts. The gateway takes a second
port there for containers, `:14000`. The suite reaches the stack
through `e2e-localhost-bridge.mjs`, which forwards the container's
`localhost:4000`, `:8080` and `:24100` to where a container reaches
each, so every URL the suite uses is `http://localhost:*` (see the
[README](../README.md#container-networking-reaching-the-host)).

**Do not use the containers' own IPs** (from `container ls`). Two things
break:

- A stale address fails every test at its sign-in with
  `connect EHOSTUNREACH` — and container IPs change on *every* stack restart.
- `19-worker-vitals` derives the worker health endpoint as
  `<gateway-host>:24100`, which is only true when the published ports share a
  host. Aim it at the gateway container and you get `ECONNREFUSED`.

`--network host` is not an option either — a Docker flag; Apple's `container`
rejects it with `Error: network host not found`.

**Run all tests:**

```sh
PW=$(node -p "require('./node_modules/@playwright/test/package.json').version")

container run --rm \
  -v "$(git rev-parse --show-toplevel):/workspace" \
  -w /workspace/e2e \
  -e E2E_EMAIL=admin@example.com \
  -e E2E_PASSWORD=password \
  -e E2E_GATEWAY_URL=http://localhost:4000 \
  -e CI=1 \
  "mcr.microsoft.com/playwright:v$PW-noble" \
  sh -c 'node e2e-localhost-bridge.mjs & sleep 1; npm test'
```

> **`npm test`, not `npx playwright test`.** The `pretest` hook runs
> `tsc --noEmit` first: skip it and an SDK signature change
> surfaces as a runtime `TypeError` minutes into a run instead of a
> file:line in seconds. `npm test` also excludes `@slow`.
>
> **Derive the image tag, never hardcode it.** It must match the installed
> library exactly.

**Run one spec:** append the spec path as the last argument:

```sh
… npm test -- specs/02-open-resource.spec.ts
```

**Run one test within a spec:** add `-g '<title substring>'`:

```sh
… npm test -- -g 'a rectangle quotes the map'
```

**Repeat to catch flakes:** add `--repeat-each 5`. A deterministic
test passes 5/5; one that races SSE fails a
fraction of the time. Use this any time a test "works on my machine"
but fails elsewhere, or before claiming a flake is fixed.

```sh
… npm test -- specs/02-open-resource.spec.ts --repeat-each 5
```

## Running from the host

If you have Node installed locally:

```sh
cd e2e
npx playwright install chromium    # one-time download, for the login page

export E2E_EMAIL=admin@example.com
export E2E_PASSWORD=password

npm test

# Without timeouts, up to the first failure, and stopping in Playwright's
# inspector at each step of a sign-in:
npm run test:debug

# Playwright's test runner UI:
npm run test:ui
```

From the **host** (not a container), `http://localhost:4000` works directly —
the stack publishes that port, and
the default in the table above already points there, so no env override and no
bridge is needed.
