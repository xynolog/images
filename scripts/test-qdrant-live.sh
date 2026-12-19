#!/usr/bin/env bash
# test-qdrant-live.sh — the Rust Qdrant store and reader held against a real Qdrant
# (`make test-qdrant-live`): packages/rust/vectors-drivers'
# examples/qdrant_live.rs, run against the launcher's Qdrant.
#
# 1. The Qdrant: the image cli's qdrant-image.sh prints at the commit the cli
#    submodule pins, run as the launcher runs one, with an API key made for
#    the run and its JWT access control on, on a network of the run's own.
# 2. The example, built with the drivers' `qdrant` feature and run in the
#    toolchain's container (rust:<channel>-bookworm) on that network, once the
#    Qdrant says it is ready: on a copy of the checkout, against the SDK's
#    crates from the SDK artifact bundle and the Protocol it was built from,
#    with cargo's registry and target directory under the XDG cache's
#    xynolog-images/rust, as scripts/test-rust.sh builds the workspace.
# 3. Both containers and the network are removed by name when the run ends,
#    however it ends.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "test-qdrant-live.sh runs on Docker, as CI does, and reaches its Qdrant by name on a network of the run's own; the runtime here is $RT" >&2
  exit 2
}
qdrant_image_script=cli/internal/launcher/scripts/qdrant-image.sh
[[ -f "$qdrant_image_script" ]] || {
  echo "$qdrant_image_script is not checked out: git submodule update --init cli" >&2
  exit 2
}
RUST_TOOLCHAIN="$(packages/rust/scripts/rust-toolchain.sh)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bash "$ROOT/build-tools/checkout-protocol.sh" "$bundle" "$ROOT/protocol"

network="xynolog-qdrant-live-$$"
qdrant="xynolog-qdrant-live-qdrant-$$"
cargo="xynolog-qdrant-live-cargo-$$"
cargo_local="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-rust-sdk.XXXXXX")"
remove() {
  docker rm --force "$cargo" >/dev/null 2>&1 || true
  docker rm --force "$qdrant" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
  rm -rf "$cargo_local"
}
trap remove EXIT
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$cargo_local"

cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
mkdir -p "$cache/registry" "$cache/target"

qdrant_image="$(sh "$qdrant_image_script")"
echo "Qdrant: $qdrant_image"
key="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
docker network create "$network" >/dev/null
docker run --detach --name "$qdrant" --network "$network" \
  --env QDRANT__SERVICE__API_KEY="$key" --env QDRANT__SERVICE__JWT_RBAC=true \
  "$qdrant_image" >/dev/null

# The example is told the Qdrant's name and port, and is given the key on
# standard input, as its header says. It starts once that Qdrant says it is
# ready: within two minutes, or the run fails.
docker run --rm --name "$cargo" --network "$network" --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$cargo_local:/sdk/cargo-local:ro" \
  --volume "$cache/registry:/usr/local/cargo/registry" \
  --volume "$cache/target:/target" \
  --env CARGO_TARGET_DIR=/target \
  --env CARGO_INCREMENTAL=0 \
  "rust:$RUST_TOOLCHAIN-bookworm" \
  bash -euc '
    host="$1" key="$2"
    mkdir /tmp/images
    tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
      | tar -C /tmp/images -xf -
    cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
    tries=0
    until curl -fs -o /dev/null "http://$host:6333/readyz"; do
      tries=$((tries + 1))
      if [ "$tries" -ge 120 ]; then
        echo "Qdrant at $host did not say it was ready within two minutes" >&2
        exit 1
      fi
      sleep 1
    done
    cd /tmp/images/packages/rust
    printf "%s\n" "$key" \
      | cargo run -p xynolog-vectors-drivers --example qdrant_live --features qdrant --locked -- "$host" 6333' \
  bash "$qdrant" "$key"
