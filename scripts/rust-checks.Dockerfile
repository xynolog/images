# The container scripts/test-rust.sh runs the Rust workspace's checks in: the
# toolchain's, with the typst compiler the worker's image ships, which the
# tests of worker/typst run. ci-images.json builds it once for each change of
# either.
ARG RUST_IMAGE
ARG TYPST_IMAGE

FROM ${TYPST_IMAGE} AS typst

FROM ${RUST_IMAGE}
COPY --from=typst /bin/typst /usr/local/bin/typst
