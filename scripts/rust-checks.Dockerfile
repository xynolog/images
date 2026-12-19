# The container scripts/test-rust.sh runs the Rust workspace's checks in: the
# toolchain's, with the typst compiler that is the worker's. test-rust.sh
# derives each argument, from rust-toolchain.toml and the worker's Dockerfile;
# there is no default.
ARG RUST_TOOLCHAIN
ARG TYPST_IMAGE

FROM ${TYPST_IMAGE} AS typst

FROM rust:${RUST_TOOLCHAIN}-bookworm
COPY --from=typst /bin/typst /usr/local/bin/typst
