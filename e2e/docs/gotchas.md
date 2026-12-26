# Known gotchas

Sharp edges, and what to do about each.

## Playwright version must match the Docker image tag

When `@playwright/test` is upgraded, pull the matching
`mcr.microsoft.com/playwright:v<version>-noble` image. A mismatch
produces a "please update docker image as well" error at test
startup. See [containers.md](containers.md).

## Container IPs change on every restart

Apple's container runtime assigns a fresh bridge IP on every
`container run` and every `container start` — not just on rebuild.
Never point the suite at one: point it at `http://localhost:4000`, with the
[bridge](../README.md#container-networking-reaching-the-host) in front of it.
See [containers.md § IP refresh](containers.md#ip-refresh).

## Naming the `:local` images is load-bearing

`make build` builds every Xynolog image as a local-only `:local`
tag — but the KB stack runs them only when its documents name them:
`ghcr.io/xynolog/xynolog-<service>:local` for each `image` in
`.xynolog/stack/*.yaml`, and the worker's in its own document, the file
`xynolog settings worker --path` prints. An image still named `:latest` is
pulled as **published**, and your local code changes are invisible.
Forgetting this leads to "why isn't my gateway code change visible?"
confusion. See [containers.md § Restarting the stack on new images](containers.md#restarting-the-stack-on-new-images).
