#!/usr/bin/env bash
# convert-instruments.sh — runs convert-instruments.rs, beside this file, on a
# knowledge base:
#
#   archivist/tools/convert-instruments.sh /path/to/kb [--confirm]
#
# The program is built and run in the toolchain's container, against the SDK's
# crates from the SDK artifact bundle, with the cargo registry and target
# directory scripts/test-rust.sh keeps. The registry's crates are built once;
# the SDK's, unpacked anew, and what stands on them are built at each run. Of
# the knowledge base, the container has its root, at its own path.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
[[ -n "${1:-}" && ($# == 1 || ($# == 2 && "$2" == --confirm)) ]] || {
  echo "usage: $0 <the knowledge base's root> [--confirm]" >&2
  exit 2
}
kb="$(cd "$1" && pwd -P)"
shift
cd "$ROOT"

source "$ROOT/build-tools/container-runtime.sh"
source "$ROOT/scripts/ci-image.sh"
RT="$(detect_container_runtime)"
image="$(ci_image copy rust)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
cargo_local="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-rust-sdk.XXXXXX")"
trap 'rm -rf "$cargo_local"' EXIT
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$cargo_local"

cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
mkdir -p "$cache/registry" "$cache/target"

# The checkout is where scripts/test-rust.sh has it: what it built there, cargo
# takes as built from here.
"$RT" run --rm --memory 6g \
  --volume "$ROOT:/tmp/images:ro" \
  --volume "$cargo_local:/sdk/cargo-local:ro" \
  --volume "$cache/registry:/usr/local/cargo/registry" \
  --volume "$cache/target:/target" \
  --volume "$kb:$kb" \
  --env CARGO_TARGET_DIR=/target \
  --env CARGO_INCREMENTAL=0 \
  "$image" \
  bash -euc '
    cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
    cd /tmp/images/packages/rust
    cargo run --quiet --locked -p xynolog-archivist-record --example convert-instruments -- "$@"' \
  bash "$kb" "$@"
