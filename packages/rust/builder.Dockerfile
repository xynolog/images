# The toolchain every Rust service's image is compiled in, its `chef` stage:
# Rust on Alpine, at the channel rust-toolchain.toml names, with the tools the
# builds run. ci-images.json builds it once for each change of what it is made
# from. Nothing of it ships.
ARG RUST_ALPINE_IMAGE
FROM ${RUST_ALPINE_IMAGE}
# make builds jemalloc, the allocator tikv-jemalloc-sys compiles into the
# binaries. curl and jq fetch the Smelter's PDFium
# (packages/rust/pdfium/fetch.sh).
RUN apk add --no-cache make curl jq
# cargo-auditable writes the crates the binary links into the binary itself,
# which is how the image scan (Trivy) sees them in an image with no Cargo.lock.
RUN cargo install cargo-auditable --locked --version 0.7.6
# cargo-chef compiles the workspace's dependencies without its source, in a
# layer whose only inputs are the manifests, the lockfile and the SDK's crates.
RUN cargo install cargo-chef --locked --version 0.1.78
