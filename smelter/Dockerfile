# The smelter image: the Smelter's binary, built here from the repository,
# with PDFium, the library it reads a PDF with, and the `tesseract` program it
# reads a scanned page with, beside it; and nothing of its source: no .rs, no
# Cargo files, no target/, no toolchain, no protocol/specs/ (the spec is
# compiled into the binary), and no Node. Nothing is built, installed or
# fetched when the container starts: the entrypoint execs the binary.
#
# Built from the repository root, with the toolchain
# rust-toolchain.toml names — the one place it is written:
#
#   --build-arg RUST_TOOLCHAIN=$(packages/rust/scripts/rust-toolchain.sh)
#
# There is no default: without it the first FROM names no image and the build
# stops, rather than building with a toolchain nothing pinned.
ARG RUST_TOOLCHAIN
ARG SDK_ARTIFACT_BUNDLE

# The toolchain (chef), the workspace's source with cargo-chef's recipe of it
# (planner), and the supervisor (supervisor) are the same in each Rust
# service's Dockerfile; so is the builder of each image whose builder builds
# the same binaries (lint:rust-images). The gateway's, the Archivist's, the
# dispatcher's, the Weaver's, the Librarian's and the Worker's build their six
# binaries in one compile, and the Smelter's builds its own.
# An image built after, or beside, another reuses what they share instead of
# compiling it again.
FROM rust:${RUST_TOOLCHAIN}-alpine AS chef
# make builds jemalloc, the allocator tikv-jemalloc-sys compiles into the binary.
RUN apk add --no-cache make
# cargo-auditable writes the crates the binary links into the binary itself,
# which is how the image scan (Trivy) sees them in an image with no Cargo.lock.
RUN cargo install cargo-auditable --locked --version 0.7.6
# cargo-chef compiles the workspace's dependencies without its source, in a
# layer whose only inputs are the manifests, the lockfile and the SDK's crates.
RUN cargo install cargo-chef --locked --version 0.1.78
WORKDIR /build

# The workspace's source, and the recipe cargo-chef reads from it: its members'
# manifests and the lockfile. A change to the source alone leaves the recipe as
# it was.
FROM chef AS planner
COPY version.json ./
# The workspace (packages/rust/Cargo.toml): cargo loads every member
# to build any one of them, so each member's crate is copied.
COPY packages/rust/Cargo.toml packages/rust/Cargo.lock packages/rust/
COPY archivist/Cargo.toml archivist/
COPY archivist/src archivist/src
COPY archivist/record/Cargo.toml archivist/record/
COPY archivist/record/src archivist/record/src
COPY archivist/staging/Cargo.toml archivist/staging/
COPY archivist/staging/src archivist/staging/src
COPY gateway/Cargo.toml gateway/
COPY gateway/src gateway/src
COPY dispatcher/Cargo.toml dispatcher/
COPY dispatcher/src dispatcher/src
COPY dispatcher/handlers/Cargo.toml dispatcher/handlers/
COPY dispatcher/handlers/src dispatcher/handlers/src
COPY dispatcher/jetstream/Cargo.toml dispatcher/jetstream/
COPY dispatcher/jetstream/src dispatcher/jetstream/src
COPY smelter/Cargo.toml smelter/
COPY smelter/src smelter/src
COPY smelter/extraction/Cargo.toml smelter/extraction/
COPY smelter/extraction/src smelter/extraction/src
COPY smelter/follow/Cargo.toml smelter/follow/
COPY smelter/follow/src smelter/follow/src
COPY smelter/pdfium/Cargo.toml smelter/pdfium/
COPY smelter/pdfium/src smelter/pdfium/src
COPY smelter/tesseract/Cargo.toml smelter/tesseract/
COPY smelter/tesseract/src smelter/tesseract/src
COPY librarian/Cargo.toml librarian/
COPY librarian/src librarian/src
COPY librarian/answers/Cargo.toml librarian/answers/
COPY librarian/answers/src librarian/answers/src
COPY weaver/Cargo.toml weaver/
COPY weaver/src weaver/src
COPY weaver/follow/Cargo.toml weaver/follow/
COPY weaver/follow/src weaver/follow/src
COPY worker/Cargo.toml worker/
COPY worker/src worker/src
COPY worker/jobs/Cargo.toml worker/jobs/
COPY worker/jobs/src worker/jobs/src
COPY worker/typst/Cargo.toml worker/typst/
COPY worker/typst/src worker/typst/src
COPY packages/rust/bolt/Cargo.toml packages/rust/bolt/
COPY packages/rust/bolt/src packages/rust/bolt/src
COPY packages/rust/core/Cargo.toml packages/rust/core/
COPY packages/rust/core/src packages/rust/core/src
COPY packages/rust/graph/Cargo.toml packages/rust/graph/
COPY packages/rust/graph/src packages/rust/graph/src
COPY packages/rust/graph-drivers/Cargo.toml packages/rust/graph-drivers/
COPY packages/rust/graph-drivers/src packages/rust/graph-drivers/src
COPY packages/rust/http-service/Cargo.toml packages/rust/http-service/
COPY packages/rust/http-service/src packages/rust/http-service/src
COPY packages/rust/inference/Cargo.toml packages/rust/inference/
COPY packages/rust/inference/src packages/rust/inference/src
COPY packages/rust/inference-drivers/Cargo.toml packages/rust/inference-drivers/
COPY packages/rust/inference-drivers/src packages/rust/inference-drivers/src
COPY packages/rust/logging/Cargo.toml packages/rust/logging/
COPY packages/rust/logging/src packages/rust/logging/src
COPY packages/rust/observability/Cargo.toml packages/rust/observability/
COPY packages/rust/observability/src packages/rust/observability/src
COPY packages/rust/service/Cargo.toml packages/rust/service/
COPY packages/rust/service/src packages/rust/service/src
COPY packages/rust/service-account/Cargo.toml packages/rust/service-account/
COPY packages/rust/service-account/src packages/rust/service-account/src
COPY packages/rust/supervisor/Cargo.toml packages/rust/supervisor/
COPY packages/rust/supervisor/src packages/rust/supervisor/src
COPY packages/rust/text/Cargo.toml packages/rust/text/
COPY packages/rust/text/src packages/rust/text/src
COPY packages/rust/vectors/Cargo.toml packages/rust/vectors/
COPY packages/rust/vectors/src packages/rust/vectors/src
COPY packages/rust/vectors-drivers/Cargo.toml packages/rust/vectors-drivers/
COPY packages/rust/vectors-drivers/src packages/rust/vectors-drivers/src
WORKDIR /build/packages/rust
RUN cargo chef prepare --recipe-path /recipe.json

# The supervisor (packages/rust/supervisor), which boot.sh runs the service
# under when the launcher sets XYNOLOG_SUPERVISE: built here alone, static, so
# every Rust image carries the same program, whatever its own builder links.
# Its dependencies compile first, from the recipe, and the binary after, from
# the source. No --locked on the cook, for the reason the builder gives; the
# build is --locked against the repository's Cargo.lock.
FROM chef AS supervisor
ARG SDK_ARTIFACT_BUNDLE
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local /sdk/cargo-local
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local/config.toml /usr/local/cargo/config.toml
COPY --from=planner /recipe.json /recipe.json
WORKDIR /build/packages/rust
RUN cargo chef cook --release -p xynolog-supervisor --recipe-path /recipe.json
COPY --from=planner /build /build
RUN cargo auditable build --release --locked -p xynolog-supervisor && \
    cp target/release/xynolog-supervisor / && \
    rm -rf target

# PDFium, as smelter/pdfium/pdfium.json pins it for the architecture the image
# is built for: fetched, held to its sha256 and unpacked whole at /opt/pdfium
# by smelter/pdfium/fetch.sh, which the Rust workspace's tests fetch it with
# too. The builder links the binary against it, and the image ships it.
FROM chef AS pdfium
RUN apk add --no-cache curl jq
COPY smelter/pdfium/pdfium.json smelter/pdfium/fetch.sh /pdfium/
RUN sh /pdfium/fetch.sh /tmp /opt/pdfium

# The Smelter's own builder (lint:rust-images), which builds its binary alone:
# the binary loads PDFium, a shared library, so it is linked against musl
# dynamically, where the other images' binaries are static. The dependencies
# compile first, from the recipe, and the binary after, from the source, both
# with crt-static off, so what the first compiled is what the second links;
# pdfium-render's PDFIUM_DYNAMIC_LIB_PATH is where the link finds PDFium. The
# registry and target/ stay in the layers, which is what a build cache keeps;
# the last step removes target/ once the binary is out of it.
FROM chef AS builder
ARG SDK_ARTIFACT_BUNDLE
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local /sdk/cargo-local
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local/config.toml /usr/local/cargo/config.toml
COPY --from=pdfium /opt/pdfium /opt/pdfium
COPY --from=planner /recipe.json /recipe.json
WORKDIR /build/packages/rust
ENV RUSTFLAGS="-C target-feature=-crt-static" \
    PDFIUM_DYNAMIC_LIB_PATH=/opt/pdfium/lib
# No --locked: cargo-chef 0.1.78 writes each member's lockfile entry as 0.0.1
# and leaves its manifest, which names no version, at cargo's 0.0.0, so the
# skeleton's lockfile is never current. The build below is --locked against
# the repository's Cargo.lock.
RUN cargo chef cook --release -p xynolog-smelter --recipe-path /recipe.json
COPY --from=planner /build /build
RUN cargo auditable build --release --locked -p xynolog-smelter && \
    cp target/release/xynolog-smelter / && \
    rm -rf target

FROM alpine:3.25
# Patch base-image OS packages so Alpine's security fixes apply even when the
# base's snapshot has not been rebuilt against them yet. With tini, what the
# Smelter runs with, each as Alpine packages it:
#
#   libgcc                  the GCC runtime (libgcc_s.so.1), which a binary
#                           linked against musl dynamically unwinds through.
#   tesseract-ocr           the `tesseract` program, which the Smelter runs
#                           once for each image of a page that has no text of
#                           its own (smelter/tesseract). It is found on the
#                           path.
#   tesseract-ocr-data-eng  the English data the program is run with. The
#                           program finds it where Alpine installs it, and
#                           reading a page reaches no network.
RUN apk upgrade --no-cache && apk add --no-cache tini libgcc tesseract-ocr tesseract-ocr-data-eng

# The uid every service image runs as. The Smelter mounts nothing: the
# anchored-text store is the Archivist's, kept over its HTTP surface.
RUN addgroup --system --gid 1001 xynolog && \
    adduser --system --uid 1001 --ingroup xynolog --home /home/xynolog xynolog

# PDFium whole: its library, where musl's loader finds it, and beside it the
# VERSION the reader's stamp reads, and the license texts of PDFium and of
# what is built into it.
COPY --from=pdfium /opt/pdfium /opt/pdfium
RUN ln -s /opt/pdfium/lib/libpdfium.so /usr/lib/libpdfium.so
COPY --from=builder /xynolog-smelter /usr/local/bin/xynolog-smelter
COPY LICENSE smelter/NOTICE /home/xynolog/
COPY --from=supervisor /xynolog-supervisor /usr/local/bin/supervise
COPY shared/boot.sh /usr/local/bin/boot.sh

USER xynolog

EXPOSE 24101

HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
  CMD wget -q -O /dev/null http://localhost:24101/health || exit 1

ENV SUPERVISE_NAME=smelter \
    SUPERVISE_PROBE=http://localhost:24101/health
ENTRYPOINT ["/sbin/tini", "--", "/usr/local/bin/boot.sh"]
# --config names where the launcher mounts the Smelter's document; the
# launcher's census (TestConfigDocumentsAreWhereTheImagesLook) reads it here.
CMD ["/usr/local/bin/xynolog-smelter", "--config", "/etc/xynolog/smelter.json"]
