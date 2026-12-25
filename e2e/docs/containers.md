# Containers and rebuild flow

The e2e harness drives the Browser **container**, which talks to the
gateway **container**. This doc describes how to rebuild the images used by
the test stack from this repository.

## The moving parts

| Container | What's inside | Where it comes from |
|---|---|---|
| `xynolog-browser` | Vite-built SPA served on `:3000` | published image, or `:local` via `make build` |
| `xynolog-<kb>-gateway` | the gateway (Rust, `gateway`) on `:4000` | published image, or `:local` via `make build` |
| `xynolog-<kb>-archivist`, `xynolog-<kb>-librarian`, `xynolog-<kb>-dispatcher`, `xynolog-worker-<name>`, `xynolog-<kb>-smelter`, `xynolog-<kb>-weaver` | The services behind the gateway: the record, search, the job queue, inference jobs, and the two projection pipelines | published images, or `:local` via `make build` |
| plus: `xynolog-<kb>-neo4j`, `xynolog-qdrant`, `xynolog-ollama`, `xynolog-postgres`, `xynolog-<kb>-nats`, `xynolog-keycloak`, `xynolog-jaeger` | Storage, inference, messaging, identity, traces | started by `xynolog start` |

A knowledge base's containers are named `xynolog-<kb>-<product>`, where
`<kb>` is its did:web domain made safe for a name: `did:web:example.org:my-kb`
runs its gateway as `xynolog-example.org-my-kb-gateway`. The Browser,
Ollama and Jaeger are shared by every knowledge base, and keep
`xynolog-<name>`. So are the workers, each `xynolog-worker-<name>`; the
knowledge base's own is `xynolog-worker-local`. See
[the launcher's names](https://github.com/xynolog/docs/blob/main/operator/services/OVERVIEW.md#the-launchers-names).

**Key fact:** `make build` builds all eight images from this checkout and tags
them `ghcr.io/xynolog/xynolog-<service>:local`. It does not publish npm
packages or push container images. `make <service>` rebuilds one
image. The knowledge base must be configured to use a `:local` image for that
image to run; an image still named `:latest` is pulled as published.

So the "full rebuild" flow depends on what changed:

| Change in | Rebuild | Restart |
|---|---|---|
| `browser` | `make browser` | browser |
| `gateway`, `archivist`, `dispatcher`, `librarian`, `smelter`, `weaver`, or `worker` | `make <service>` | the stack: `xynolog start` |
| Several images or shared image inputs | `make build` | the affected services |

## Apple container CLI primer

Everything is one container per service on the `192.168.64.0/24`
bridge. No compose, no swarm.

```sh
container ls                              # list running
container ls | grep xynolog-              # list the dev stack
container stop <name>                     # graceful stop
container logs <name>                     # tail logs (add -f to follow)
container exec <name> <cmd>               # run a command inside
container image ls                        # list local images
container inspect <name>                  # JSON dump — mounts, env, IP, etc.
```

Use `container logs --follow xynolog-<kb>-gateway` when diagnosing a failing test
— the gateway's structured logs often reveal whether a bus handler
actually ran. (`xynolog logs`, from the KB directory, follows all
services at once with `[svc]` prefixes.)

## <a name="ip-refresh"></a>IP refresh after every restart

Apple's container runtime assigns a **fresh bridge IP** on every
`container run` and every `container start`. The `192.168.64.x` value
from your last session is stale the moment either the gateway or
Browser restarts, even if you didn't rebuild.

Symptom: every request in your first test times out because the
browser is dialing a dead address.

```sh
container ls | grep -E 'xynolog-(browser|.+-gateway)'    # inspection only
```

> Useful for *seeing* what is running. Do **not** feed these IPs to the e2e
> suite — they change on every restart, and pointing the suite at the gateway
> container also breaks `19-worker-vitals`, which expects the worker `local`'s `:24100`
> on the same host as the gateway. Use `192.168.64.1` for both URLs.

## Building the `:local` images

```sh
make build                      # build all eight images
make browser                    # build one image
make gateway
```

The script:

1. Detects the available container runtime, or uses `CONTAINER_RUNTIME` if set.
2. Builds the selected image or all eight images from their Dockerfiles.
3. Tags the images `ghcr.io/xynolog/xynolog-<service>:local` in that runtime.

Images remain local and are not pushed.

## Restarting the stack on new images

The stack is run from the KB project directory, not this repo. For the
template KB:

```sh
cd /path/to/kb-template
# The documents in .xynolog/stack/ name the :local images, and the
# Browser's and the workers' own documents name theirs (once):
perl -pi -e 's#(xynolog-browser):\S+#$1:local#' "$(xynolog settings browser --path)"
perl -pi -e 's#(xynolog-worker):\S+#$1:local#' "$(xynolog settings worker --path)"
# xynolog start reads ANTHROPIC_API_KEY from env when --config anthropic.
# Source your secrets first if it's not already exported.
xynolog start --config anthropic
echo password | xynolog useradd --email admin@example.com
```

The `ollama-gemma` Inference document avoids the API-key requirement if
you only need to exercise non-inference paths.

`xynolog start` stops and recreates the running containers, so their IPs
change. **That is exactly why e2e should not use them** — target the host
bridge gateway `192.168.64.1`, which routes to the published ports and is
stable across restarts. See
[running.md](running.md#running-from-a-container-recommended-on-macos).

## Playwright image tag must match `@playwright/test`

The container invocation must use a tag matching the installed
`@playwright/test`. Derive it (`PW=$(node -p "require('./node_modules/@playwright/test/package.json').version")`)
rather than hardcoding. If `npm install` upgrades the library, pull the
matching image:

```sh
container image pull mcr.microsoft.com/playwright:v<version>-noble
```

A mismatch produces a "please update docker image as well" error at
test startup.
