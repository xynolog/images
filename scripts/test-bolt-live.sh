#!/usr/bin/env bash
# test-bolt-live.sh — the Bolt client held against a real Neo4j
# (`make test-bolt-live`): packages/rust/bolt's examples/bolt_live.rs, run
# against the launcher's Neo4j.
#
# 1. The Neo4j: the image cli's neo4j-image.sh prints at the commit the cli
#    submodule pins, run as the launcher runs one, with a password made for
#    the run (NEO4J_AUTH) and a default database of the run's own
#    (NEO4J_initial_dbms_default__database), on a network of the run's own.
# 2. The example, run in the toolchain's container (rust:<channel>-bookworm)
#    on that network, once the Neo4j answers on its HTTP port, as the
#    launcher waits for one: on a copy of the checkout, against the SDK's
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
  echo "test-bolt-live.sh runs on Docker, as CI does, and reaches its Neo4j by name on a network of the run's own; the runtime here is $RT" >&2
  exit 2
}
neo4j_image_script=cli/internal/launcher/scripts/neo4j-image.sh
[[ -f "$neo4j_image_script" ]] || {
  echo "$neo4j_image_script is not checked out: git submodule update --init cli" >&2
  exit 2
}
RUST_TOOLCHAIN="$(packages/rust/scripts/rust-toolchain.sh)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bash "$ROOT/build-tools/checkout-protocol.sh" "$bundle" "$ROOT/protocol"

network="xynolog-bolt-live-$$"
neo4j="xynolog-bolt-live-neo4j-$$"
cargo="xynolog-bolt-live-cargo-$$"
cargo_local="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-rust-sdk.XXXXXX")"
remove() {
  docker rm --force "$cargo" >/dev/null 2>&1 || true
  docker rm --force "$neo4j" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
  rm -rf "$cargo_local"
}
trap remove EXIT
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$cargo_local"

cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
mkdir -p "$cache/registry" "$cache/target"

neo4j_image="$(sh "$neo4j_image_script")"
echo "Neo4j: $neo4j_image"
password="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
database=bolt-live
docker network create "$network" >/dev/null
# The launcher's memory for its Neo4j, and its environment: NEO4J_AUTH
# handed from this process's, not written on the command line.
NEO4J_AUTH="neo4j/$password" docker run --detach --name "$neo4j" --network "$network" --memory 2g \
  --env NEO4J_ACCEPT_LICENSE_AGREEMENT=yes --env NEO4J_AUTH \
  --env NEO4J_initial_dbms_default__database="$database" \
  "$neo4j_image" >/dev/null

# The example is told the Neo4j's name, Bolt port, user and database, and is
# given the password on standard input, as its header says. It starts once
# that Neo4j answers on its HTTP port: within three minutes, or the run fails.
docker run --rm --name "$cargo" --network "$network" --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$cargo_local:/sdk/cargo-local:ro" \
  --volume "$cache/registry:/usr/local/cargo/registry" \
  --volume "$cache/target:/target" \
  --env CARGO_TARGET_DIR=/target \
  --env CARGO_INCREMENTAL=0 \
  "rust:$RUST_TOOLCHAIN-bookworm" \
  bash -euc '
    host="$1" password="$2" database="$3"
    mkdir /tmp/images
    tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
      | tar -C /tmp/images -xf -
    cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
    tries=0
    until curl -fs -o /dev/null "http://$host:7474/"; do
      tries=$((tries + 1))
      if [ "$tries" -ge 180 ]; then
        echo "Neo4j at $host did not answer on its HTTP port within three minutes" >&2
        exit 1
      fi
      sleep 1
    done
    cd /tmp/images/packages/rust
    printf "%s\n" "$password" \
      | cargo run -p xynolog-bolt --example bolt_live --locked -- "$host" 7687 neo4j "$database"' \
  bash "$neo4j" "$password" "$database"
