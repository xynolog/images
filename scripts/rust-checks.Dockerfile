# The container scripts/test-rust.sh runs the Rust workspace's checks in: the
# toolchain's, with the typst compiler the worker's image ships, which the
# tests of packages/rust/typst run, and strace, with which the Archivist's
# tests watch its flushes and fail them. ci-images.json builds it once for each
# change of this file or of either image.
ARG RUST_IMAGE
ARG TYPST_IMAGE

FROM ${TYPST_IMAGE} AS typst

FROM ${RUST_IMAGE}
COPY --from=typst /bin/typst /usr/local/bin/typst
RUN apt-get update && apt-get install -y --no-install-recommends strace \
  && rm -rf /var/lib/apt/lists/*
