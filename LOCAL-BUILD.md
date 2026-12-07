# Local image builds

The root [Makefile](Makefile) is the supported build interface:

```sh
make help
make build
make shared
make worker
make clean
```

`make build` (the default) builds the eight images from their Dockerfiles using Docker, Podman, or Apple Container. It detects an available runtime, preferring Apple Container, then Docker, then Podman. Set `CONTAINER_RUNTIME` to select one explicitly.

`make shared` builds the four Python distributions in `shared/python/` (graph, vectors, inference, and service) in a Python 3.12 container, with the uv release the Python images build with (`scripts/tool-image.sh uv`). It writes the wheel and source archive files to `${XDG_CACHE_HOME:-~/.cache}/xynolog-images/local/python/packages/` without building any container images.

Each image is tagged locally as `ghcr.io/xynolog/xynolog-<name>:local`. Builds do not push images. `make clean` removes those local tags and the local shared-package distributions, while retaining staged SDK artifacts.

The Dockerfiles use the repository root as build context because they copy shared runtime files, the staged SDK bundle and Protocol's specs as well as each service's source. Images pins no Protocol of its own: a build checks Protocol out at `protocol/`, which git ignores, at the commit the SDK bundle of `upstream.lock.json` records (`build-tools/checkout-protocol.sh`).
