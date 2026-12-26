# End-to-End Smoke Tests

Playwright tests that drive a locally running stack through its gateway, by
the TypeScript SDK, as an app does. Intended to catch cross-layer regressions
(SSE timing, bus round-trips, a job that reports success and stored nothing)
that unit and component tests can't.

The SDK is the one the images are built with. No app's pages are opened: the
one page a test opens is the issuer's login page, to sign in.

## Stack smoke test

The image repository builds images only. The optional real-stack smoke script
uses the separately installed `xynolog` CLI (set `XYNOLOG` to its executable path
if needed) to start a knowledge base from the selected images. It gives the
suite the SDK's packages too, built from the checkout `SDK_REPO` names
(`../sdk`), or taken from the bundle `SDK_ARTIFACTS` names:

```sh
make build
make stack-up
make e2e
make stack-down
make smoke                 # self-cleaning combined flow
```

Set `SMOKE_TAG` to use another image tag. `E2E_SCRIPT`, `E2E_MODEL`, and
`E2E_ARGS` configure the suite; for example:

```sh
make e2e E2E_SCRIPT=test:slow E2E_MODEL=gemma4:26b E2E_ARGS='specs/21-large-doc-assisted-linking.spec.ts --repeat-each=5'
```

`make e2e` expects a stack started with `make stack-up`. On failure it leaves
the test KB running for inspection; `make stack-down` cleans up the stack and
any failed test KBs. `make smoke` always attempts teardown.

A published image tag can replace `local`. `e2e` creates a separate test KB and
user, runs Playwright in the pinned Playwright container, and waits for its job
queue to drain. Successful runs clean up automatically; failed runs remain for
inspection until `down`. Use `--script` to choose an npm script, `--model` to
choose the test KB's model, and arguments after `--` for Playwright.

## Quick start

Prereqs: the dev stack is up, with its ports published on the host. Full
rebuild/start flow in [docs/containers.md](docs/containers.md).

Install the suite the first time, and again when the SDK or the lockfile
changes. From the root of this repository:

```sh
# An SDK checkout, at the commit the stack's images were built with.
export SDK_REPO=../sdk
# Its packages, in e2e/.sdk, where package.json looks for them.
python3 e2e/scripts/stage-sdk.py "$(bash build-tools/prepare-sdk-artifacts.sh typescript)" e2e
cd e2e
npm ci
```

Then, from this directory:

```sh
# The image tag MUST match the installed library — see "Version pinning" below.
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

> **`localhost`, through the bridge.** `e2e-localhost-bridge.mjs` forwards the
> container's `localhost` ports to the host bridge address, `192.168.64.1`,
> where a container reaches the stack. See
> [Container networking](#container-networking-reaching-the-host) for why.
>
> A container's own IP (from `container ls`) fails twice over:
>
> - **Container IPs change on every stack restart.** Reusing an address read
>   even minutes earlier fails every test at its sign-in, with
>   `connect EHOSTUNREACH <ip>:4000`.
> - **It splits services across hosts.** `19-worker-vitals` derives the
>   worker's health endpoint as `<gateway-host>:24100`, because the published
>   ports are co-located on the host. Point the suite at the *gateway
>   container's* IP and that becomes the gateway's own `:24100`, which nothing
>   is listening on — `ECONNREFUSED`.
>
> `--network host` does not help: it is a Docker flag, and Apple's `container`
> rejects it with `Error: network host not found`.

> Use `npm test`, not `npx playwright test`: the `pretest` hook typechecks
> the specs first (`tsc --noEmit`) and aborts before running any. Bypassing it
> means an SDK signature change surfaces as a runtime `TypeError` minutes in,
> instead of a file:line. CI's `make check-e2e` runs the same check.

> If every test fails at its sign-in with a network error, the Playwright
> container can't reach the host-published gateway — see
> [Container networking](#container-networking-reaching-the-host).

## Version pinning: the image must match the installed library

Playwright refuses to run when the browser image and the `@playwright/test`
library disagree, so the tag is not decorative. Derive it rather than typing
it — `$PW` above reads the version off disk, which is the one source that
cannot be stale relative to what is about to run.

Dependabot bumps `package.json` and `package-lock.json` together, but
nothing installs them here, so the declared and installed versions diverge
silently until someone runs `npm ci`; a hard-coded tag would make a third.
After a Dependabot bump, sync before running:

```sh
npm ci        # installs the lockfile EXACTLY; never rewrites it
```

Use `npm ci`, not `npm install`: `ci` cannot alter `package-lock.json`, so
syncing your `node_modules` can never quietly re-resolve the suite's
dependencies for everyone else. The lockfile is tracked and is the authority.

It says nothing of the SDK's four packages but where they are, `.sdk/`, since
the SDK pin says which they are. When a new SDK needs other packages than the
last, `make check-e2e` fails, and `make lock-e2e` writes the lockfile again.

## Container networking: reaching the host

The suite runs in a Playwright **container**, but the stack is published on
the **host**. Inside the container `localhost` is the container itself, and a
container's own IP changes on every restart.

Under Apple `container` the stack publishes what a person opens on the Mac's
loopback, which no container reaches, and what the containers dial on the
**host bridge address**, `192.168.64.1`, which every container reaches and
which is stable across restarts. The gateway, which a person and a container
both open, takes a second port there, 10000 above its own: `:14000`.

`e2e-localhost-bridge.mjs` joins the two. Run inside the container, it listens
on the container's `localhost` and forwards each port to where a container
reaches it: `:4000`→`:14000`, and `:8080` (Keycloak) and
`:24100` (the worker's health) as they are. The suite then uses
`http://localhost:*` throughout, which is where the stack says it is: a
sign-in goes to the issuer the gateway names, `http://localhost:8080`. The
launcher's tests hold the bridge's ports to the launcher's own.

Under Docker, `tests/stack/smoke-stack.sh e2e` runs the suite with
`--network host`, where `localhost` is the host, and starts no bridge.

## Docs

- [Running tests](docs/running.md) — invocation, single spec,
  `--repeat-each`, host vs. container.
- [Containers and rebuild flow](docs/containers.md) — Apple container
  CLI, rebuilding images after code changes, IP refresh, Playwright
  image tag.
- [Writing tests](docs/writing.md) — spec template, the fixtures, a
  document of the test's own, waiting without sleeping.
- [Debugging failures](docs/debugging.md) — the report, the wire log,
  diagnostic specs, gateway-log tailing, instrument don't speculate.
- [Bus logging](docs/bus-logging.md) — the wire logger, in the suite's
  clients and in every service.
- [Jaeger evidence](docs/jaeger.md) — the fixture that pulls the
  distributed traces of a failed test's time window and attaches them to
  the Playwright report.
- [Live monitoring](docs/live-monitoring.md) — sibling workflow for
  bug-hunting on the running stack (no Playwright). Streaming
  per-container error tails + on-demand snapshot of the last N
  seconds across logs and Jaeger spans. How "live monitoring caught
  X" turns into "e2e spec Y".
- [Known gotchas](docs/gotchas.md) — sharp edges.

## The specs

[`specs/`](specs) holds one `NN-short-name.spec.ts` per path it
guards; a regression in that path fails that spec. Specs tagged
`@slow` run only under `npm run test:slow`.

Tests tagged `@model` pass or fail on what the inference model returns: a
delegated job's annotations, a generation, a structured reply. A model too small
to answer in valid JSON, or too slow on the machine, fails them while every
other test passes. They are in the default tier, which `npm test` runs;
`npm run test:model` runs them alone. `make e2e` runs `npm run test:ci`, the
default tier without them, unless `E2E_SCRIPT` names another: on a four-core
runner with no GPU, neither `gemma3:270m` nor `gemma3:1b` answered them
correctly within their timeouts.

## Scope

- **Not a gate on pull requests.** Run it against a stack you brought up.
- **Own documents.** A test uploads its own copy of what it works on
  ([`fixtures/documents.ts`](fixtures/documents.ts)), so nothing an earlier
  test or run left changes what it finds. It leaves its copy behind.
- **Real sign-in.** Each test signs in as an app does, at the launcher-run
  Keycloak: a page of Chromium types the credentials into its login page. An
  account's first sign-in asks for a name, which `xynolog useradd` does not
  set, and the suite gives one.
- **One worker, no retries.** Specs share the knowledge base; a flake is
  diagnosed, not retried away.

## CI

Continuous integration builds the image set with `make build`. The real-stack
e2e smoke requires a running container engine, Ollama or another configured
inference provider, and an installed `xynolog` CLI, so it is run explicitly with
`tests/stack/smoke-stack.sh` rather than as part of the default image build.

## Running against freshly-built images

Build the image set from this checkout, then use a KB configured for the local
tags with `xynolog`:

```sh
make build
# In a knowledge base directory, update configured image references to :local,
# then run the stack with xynolog using that configuration.
xynolog start
```

The standalone `tests/stack/smoke-stack.sh` automates this flow for a fresh KB.
The specs can also run directly against a stack already running on
the host; see the [Quick start](#quick-start).

## Gotchas

- **Apple Container `--rm` is unreliable.** Stopped xynolog-* containers
  often linger and conflict on next start with `Error: container with
  id xynolog-foo already exists`. Wipe with `container stop $name &&
  container rm $name` before retrying.
- **Host Ollama needs `OLLAMA_HOST=0.0.0.0`.** Otherwise the gateway
  container can't reach it. Either configure Ollama Desktop with
  `launchctl setenv OLLAMA_HOST 0.0.0.0` (and quit/relaunch), or use
  `xynolog start --config anthropic` to skip Ollama entirely.
- **Code changes require rebuilding the `:local` images.** Rerun `make build`:
  `make stack-up` starts the images there are, and builds none. On a stack you
  started yourself, then restart it with `xynolog start`, its documents naming
  the `:local` images. Without the
  rebuild + restart, you'll run yesterday's images with today's source.
- **The suite's own spans are not exported.** Gateway / worker / smelter
  produce traces; the suite's client does not. End-to-end traces
  therefore start at `bus.dispatch:*` (server-side EMIT receive)
  rather than the client's `bus.emit:*`.
