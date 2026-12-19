#!/usr/bin/env bash
# test-rust.sh — the Rust workspace's checks (`make test-rust`): its format,
# its lints, its tests and its dependency boundaries
# (packages/rust/scripts/check-dependency-boundaries.sh), at packages/rust.
#
#   scripts/test-rust.sh [part ...]
#   scripts/test-rust.sh --list      the parts, one to a line
#
# The checks are in three parts, which CI runs in jobs of their own, side by
# side. With none named, every part runs, one after another.
#
#   workspace  the format, the lints, the tests and the dependency boundaries
#              of the whole workspace, with every feature on
#   drivers    the drivers again, with their vendor and server features off,
#              and the graph's with each server's alone
#   alpine     the tests of the crates that are tested where the Smelter's
#              image and the supervisor's run
#
# The first two run in the container scripts/rust-checks.Dockerfile builds, on a
# copy of the checkout, against the SDK's crates from the SDK artifact bundle, staged
# as the crates job and the Rust images stage them. The container is the
# toolchain's (rust:<channel>-bookworm, the channel rust-toolchain.toml names)
# with the `typst` compiler the worker's image ships, which the tests of
# worker/typst run. Every check runs, and the run fails if any did.
#
# Cargo's registry and target directory outlive the container, under the XDG
# cache's xynolog-images/rust, so a run compiles only what changed since the
# last one. CI's rust jobs cache that directory, each part's apart.
# Incremental compilation is off: its session locks are the container user's
# alone, so the runner could not read them to save the cache, and a restored
# target gains nothing by it.
#
# The Smelter's drivers are tested in a second container, rust:<channel>-alpine,
# where what they drive is installed: Alpine's `tesseract` program and its
# English data, `make`, which the Smelter's allocator (jemalloc) is built
# with as the images' builders build it, and the PDFium
# smelter/pdfium/pdfium.json pins, fetched and unpacked at /opt/pdfium by
# smelter/pdfium/fetch.sh as the Smelter's image build fetches it, with its
# library where musl's loader looks. They are built as
# the Smelter's image builds them, dynamic against musl, so PDFium is linked
# when the binary is (pdfium-render's PDFIUM_DYNAMIC_LIB_PATH), into a target
# of their own beside the first. The supervisor is tested there too: its
# tests run it beside shared/supervise.sh, whose `sh` and `wget` are
# busybox's there, as they are in the images, and as root, which
# `/xynolog-state` needs. The first container lints the crates of the
# second, and tests every other crate.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"

PARTS=(workspace drivers alpine)
if [[ "$*" == --list ]]; then
  printf '%s\n' "${PARTS[@]}"
  exit
fi
if (($# == 0)); then set -- "${PARTS[@]}"; fi
for part in "$@"; do
  [[ " ${PARTS[*]} " == *" $part "* ]] || {
    echo "No part of the Rust checks is $part. The parts: ${PARTS[*]}" >&2
    exit 2
  }
done

source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
RUST_TOOLCHAIN="$(packages/rust/scripts/rust-toolchain.sh)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bash "$ROOT/build-tools/checkout-protocol.sh" "$bundle" "$ROOT/protocol"
cargo_local="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-rust-sdk.XXXXXX")"
trap 'rm -rf "$cargo_local"' EXIT
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$cargo_local"

cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
mkdir -p "$cache/registry" "$cache/target" "$cache/target-alpine" "$cache/pdfium"

# The crates tested only in the second container.
alpine_only=(xynolog-smelter xynolog-smelter-pdfium xynolog-smelter-tesseract xynolog-supervisor)

# in_toolchain <commands> [argument ...]: runs the commands, in bash, in the
# toolchain's container, at packages/rust in a copy of the checkout, with the
# arguments theirs.
in_toolchain() {
  local typst_image
  typst_image="$(scripts/tool-image.sh typst)" || return
  "$RT" build \
    --build-arg "RUST_TOOLCHAIN=$RUST_TOOLCHAIN" \
    --build-arg "TYPST_IMAGE=$typst_image" \
    --tag xynolog-images-rust-checks \
    --file scripts/rust-checks.Dockerfile scripts || return
  "$RT" run --rm --memory 6g \
    --volume "$ROOT:/source:ro" \
    --volume "$cargo_local:/sdk/cargo-local:ro" \
    --volume "$cache/registry:/usr/local/cargo/registry" \
    --volume "$cache/target:/target" \
    --env CARGO_TARGET_DIR=/target \
    --env CARGO_INCREMENTAL=0 \
    xynolog-images-rust-checks \
    bash -euc '
      mkdir /tmp/images
      tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
        | tar -C /tmp/images -xf -
      cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
      cd /tmp/images/packages/rust
      commands="$1"
      shift
      eval "$commands"' bash "$@"
}

workspace() {
  in_toolchain '
    status=0
    cargo fmt --all --check || status=1
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings || status=1
    excluded=()
    for crate in "$@"; do excluded+=(--exclude "$crate"); done
    cargo test --workspace "${excluded[@]}" --all-features --locked --no-fail-fast || status=1
    bash scripts/check-dependency-boundaries.sh || status=1
    exit "$status"' "${alpine_only[@]}"
}

drivers() {
  in_toolchain '
    status=0
    # The drivers with no vendor or server feature on: what a build without them compiles, and refuses. Of the
    # graph drivers, that is the memory store alone.
    for drivers in xynolog-vectors-drivers xynolog-graph-drivers xynolog-inference-drivers; do
      cargo clippy -p "$drivers" --all-targets --no-default-features --locked -- -D warnings || status=1
      cargo test -p "$drivers" --no-default-features --locked --no-fail-fast || status=1
    done
    # The graph drivers with each server feature alone, which links only what that server is reached by.
    for feature in janusgraph neo4j; do
      cargo clippy -p xynolog-graph-drivers --all-targets --no-default-features --features "$feature" --locked -- -D warnings || status=1
      cargo test -p xynolog-graph-drivers --no-default-features --features "$feature" --locked --no-fail-fast || status=1
    done
    exit "$status"'
}

alpine() {
  "$RT" run --rm --memory 6g \
    --volume "$ROOT:/source:ro" \
    --volume "$cargo_local:/sdk/cargo-local:ro" \
    --volume "$cache/registry:/usr/local/cargo/registry" \
    --volume "$cache/target-alpine:/target" \
    --volume "$cache/pdfium:/pdfium" \
    --env CARGO_TARGET_DIR=/target \
    --env CARGO_INCREMENTAL=0 \
    "rust:$RUST_TOOLCHAIN-alpine" \
    sh -euc '
      apk add --no-cache --quiet curl jq make tesseract-ocr tesseract-ocr-data-eng
      mkdir /tmp/images
      tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
        | tar -C /tmp/images -xf -
      cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
      sh /tmp/images/smelter/pdfium/fetch.sh /pdfium /opt/pdfium
      ln -s /opt/pdfium/lib/libpdfium.so /usr/lib/libpdfium.so
      export RUSTFLAGS="-C target-feature=-crt-static" PDFIUM_DYNAMIC_LIB_PATH=/opt/pdfium/lib
      cd /tmp/images/packages/rust
      picked=""
      for crate in "$@"; do picked="$picked -p $crate"; done
      status=0
      cargo test $picked --locked --no-fail-fast || status=1
      sh /tmp/images/smelter/pdfium/check-pdfium-api.sh || status=1
      exit "$status"' sh "${alpine_only[@]}"
}

failed=()
for part in "$@"; do
  echo "==> The Rust checks: $part"
  "$part" || failed+=("$part")
done
if ((${#failed[@]})); then
  echo "Failed: the Rust checks' ${failed[*]} part(s), of $*" >&2
  exit 1
fi
