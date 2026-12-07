# Image scripts

`scripts/build-session.sh` powers the Makefile's image build targets. It detects Docker, Podman, or Apple Container and builds selected image directories. `scripts/clean.sh` removes the local tags created by that build. Both, and CI's image grouping, take the images and each one's SDK language from the Makefile's groups through `scripts/image-groups.sh`. CI builds only the images a change affects: `scripts/changed-images.py` reads each image's inputs from its Dockerfile's copies, its language's shared code and what every build reads, and groups the affected ones.

`scripts/build-shared-python.sh` builds the shared Python distributions (`shared/python/*`) in a container and stages them at `.local/shared-python-packages`, where the Python images' Dockerfiles copy them from. The local build and `publish-service-images.yml` both run it.

`scripts/tool-image.sh` prints the image the Python images' Dockerfiles copy a build tool from: uv, which every Python image's Dockerfile must take from one image, or the worker's typst. Those Dockerfile lines are the one place the tools' versions are written; `scripts/test-python.sh` and `scripts/build-shared-python.sh` read them through it.

Images pins no Protocol of its own. `scripts/stage-sdk-artifacts.sh` and `scripts/test-rust.sh` run `build-tools/checkout-protocol.sh <bundle> protocol`, which checks Protocol out at `protocol/`, which git ignores, at the commit the SDK bundle records it was built from, so every build and check reads that Protocol.

`scripts/test-rust.sh`, `scripts/test-python.sh`, `scripts/test-browser.sh` and `scripts/check-e2e.sh` power `make test-rust`, `make test-python`, `make test-browser` and `make check-e2e`, which CI runs: each runs its checks in a container, against the SDK bundle. `make test-python` checks each directory with a pyproject.toml, the root's among them: the tooling project for the scripts under `scripts/` and `e2e/scripts/` and the tests under `tests/`. `make check-e2e` runs e2e's type check and its Prettier format check. `scripts/python-checks.Dockerfile` is the Python checks' container. `scripts/browser-container.sh` installs the Browser's dependencies in its build container, for `scripts/build-browser-package.sh` to build the package there and `scripts/test-browser.sh` to check it there.

The `check-*-image.sh` scripts and `check-*.mjs` files support image validation and repository maintenance. `shared/boot.sh` and `shared/supervise.sh` are copied into the runtime images by their Dockerfiles.

`scripts/release-version.sh` is the one reader of the release every release workflow runs at: version.json's `YY.M.N` and its tag `v<version>`. `scripts/image-tags.sh` names the tags each published image carries.
