# Local image builds

The root [Makefile](Makefile) is the supported build interface:

```sh
make help
make build
make worker
make clean
```

`make build` (the default) builds the eight images from their Dockerfiles using Docker, Podman, or Apple Container. It detects an available runtime, preferring Apple Container, then Docker, then Podman. Set `CONTAINER_RUNTIME` to select one explicitly.

Each image is tagged locally as `ghcr.io/xynolog/xynolog-<name>:local`. Builds do not push images. `make clean` removes those local tags, while retaining staged SDK artifacts.

The images a build starts from, and the ones the checks run in, come from `ghcr.io/xynolog`, as [ci-images.json](ci-images.json) declares: copies of upstream images, and images made once for each change of what they are made from. A build makes one of those here only where the package has none, as after a change of its Dockerfile.

The Dockerfiles use the repository root as build context because they copy shared runtime files, the staged SDK bundle and Protocol's specs as well as each service's source. Images pins no Protocol of its own: a build checks Protocol out at `protocol/`, which git ignores, at the commit the SDK bundle of `upstream.lock.json` records (`build-tools/checkout-protocol.sh`).
