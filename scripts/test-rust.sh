#!/usr/bin/env bash
# test-rust.sh — the Rust workspace's checks (`make test-rust`): its format,
# its lints, its tests and its dependency boundaries
# (packages/rust/scripts/check-dependency-boundaries.sh), at packages/rust.
#
# They run in the toolchain's container (rust:<channel>-bookworm, the channel
# rust-toolchain.toml names), on a copy of the checkout, against the SDK's
# crates from the SDK artifact bundle, staged as the crates job and the Rust
# images stage them. Every check runs, and the run fails if any did.
#
# Cargo's registry and target directory outlive the container, under the XDG
# cache's xynolog-images/rust, so a run compiles only what changed since the
# last one. CI's rust job caches that directory. Incremental compilation is
# off: its session locks are the container user's alone, so the runner could
# not read them to save the cache, and a restored target gains nothing by it.
#
# The Smelter's drivers are tested in a second container, rust:<channel>-alpine,
# where what they drive is installed: Alpine's `tesseract` program and its
# English data, `make`, which the Smelter's allocator (jemalloc) is built
# with as the images' builders build it, and the PDFium
# smelter/pdfium/pdfium.json pins for the
# machine's architecture, held to its sha256 and unpacked whole at
# /opt/pdfium, with its library where musl's loader looks. They are built as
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

status=0
"$RT" run --rm --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$cargo_local:/sdk/cargo-local:ro" \
  --volume "$cache/registry:/usr/local/cargo/registry" \
  --volume "$cache/target:/target" \
  --env CARGO_TARGET_DIR=/target \
  --env CARGO_INCREMENTAL=0 \
  "rust:$RUST_TOOLCHAIN-bookworm" \
  bash -euc '
    mkdir /tmp/images
    tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
      | tar -C /tmp/images -xf -
    cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
    cd /tmp/images/packages/rust
    status=0
    cargo fmt --all --check || status=1
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings || status=1
    excluded=()
    for crate in "$@"; do excluded+=(--exclude "$crate"); done
    cargo test --workspace "${excluded[@]}" --all-features --locked --no-fail-fast || status=1
    # The vector drivers with no vendor feature on: what a build without them compiles, and refuses.
    cargo clippy -p xynolog-vectors-drivers --all-targets --no-default-features --locked -- -D warnings || status=1
    cargo test -p xynolog-vectors-drivers --no-default-features --locked --no-fail-fast || status=1
    bash scripts/check-dependency-boundaries.sh || status=1
    exit "$status"' bash "${alpine_only[@]}" || status=1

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
    pin=/tmp/images/smelter/pdfium/pdfium.json
    case "$(uname -m)" in
      x86_64) arch=amd64 ;;
      aarch64) arch=arm64 ;;
      *) echo "smelter/pdfium/pdfium.json pins no PDFium for $(uname -m)" >&2; exit 1 ;;
    esac
    build="$(jq -er .build "$pin")"
    name="$(jq -er --arg arch "$arch" ".archives[\$arch].name" "$pin")"
    sha256="$(jq -er --arg arch "$arch" ".archives[\$arch].sha256" "$pin")"
    archive="/pdfium/$sha256.tgz"
    if [ ! -f "$archive" ]; then
      curl --fail --silent --show-error --location --output "$archive.part" \
        "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F$build/$name"
      echo "$sha256  $archive.part" | sha256sum -c -s -
      mv "$archive.part" "$archive"
    fi
    echo "$sha256  $archive" | sha256sum -c -s -
    mkdir /opt/pdfium
    tar -C /opt/pdfium -xzf "$archive"
    ln -s /opt/pdfium/lib/libpdfium.so /usr/lib/libpdfium.so
    export RUSTFLAGS="-C target-feature=-crt-static" PDFIUM_DYNAMIC_LIB_PATH=/opt/pdfium/lib
    cd /tmp/images/packages/rust
    picked=""
    for crate in "$@"; do picked="$picked -p $crate"; done
    status=0
    cargo test $picked --locked --no-fail-fast || status=1
    sh /tmp/images/smelter/pdfium/check-pdfium-api.sh || status=1
    exit "$status"' sh "${alpine_only[@]}" || status=1

exit "$status"
