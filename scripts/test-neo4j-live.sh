#!/usr/bin/env bash
# test-neo4j-live.sh — the graph's Neo4j store and readers held against a real Neo4j
# (`make test-neo4j-live`): packages/rust/graph-drivers' examples/neo4j_live.rs,
# and then shared/python/graph's tests/neo4j_live.py, each against a Neo4j of
# its own, the launcher's.
#
# 1. Each Neo4j: the image cli's neo4j-image.sh prints at the commit the cli
#    submodule pins, in the memory the launcher's row for it gives it
#    (scripts/launcher-memory.sh), with a password made for the run
#    (NEO4J_AUTH), as the launcher runs one, on a network of the run's own.
#    Its default database is the one a Neo4j makes, `neo4j`, which both legs
#    ask.
# 2. The Rust leg: the example, built with the drivers' default features and
#    run in the toolchain's container (rust:<channel>-bookworm) on that
#    network, once its Neo4j answers on its HTTP port, as the launcher waits
#    for one: on a copy of the checkout, against the SDK's crates from the SDK
#    artifact bundle and the Protocol it was built from, with cargo's registry
#    and target directory under the XDG cache's xynolog-images/rust, as
#    scripts/test-rust.sh builds the workspace. It is told the Neo4j's Bolt
#    address and its Query API's, and given the password on standard input.
# 3. The Python reader's leg, against a fresh Neo4j: shared/python/graph's
#    environment, exactly its uv.lock, in the container Python's checks run
#    in (scripts/python-checks-image.sh), with uv's cache under the XDG
#    cache's xynolog-images/python, as scripts/test-python.sh runs them; then
#    its live tests, which put the graph they read there themselves, told the
#    Neo4j's name and password as they read them (NEO4J_HOST, NEO4J_PASSWORD),
#    once that Neo4j answers on its HTTP port.
# 4. Both legs run, and the run fails if either did. A Neo4j's log is printed
#    when its leg fails. Every container and the network are removed by name
#    when the run ends, however it ends.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "test-neo4j-live.sh runs on Docker, as CI does, and reaches its Neo4j by name on a network of the run's own; the runtime here is $RT" >&2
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
staged="$(scripts/python-checks-image.sh)"

network="xynolog-neo4j-live-$$"
rust_neo4j="xynolog-neo4j-live-rust-$$"
python_neo4j="xynolog-neo4j-live-python-$$"
cargo="xynolog-neo4j-live-cargo-$$"
python="xynolog-neo4j-live-python-checks-$$"
cargo_local="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-rust-sdk.XXXXXX")"
remove() {
  docker rm --force "$cargo" "$python" "$rust_neo4j" "$python_neo4j" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
  rm -rf "$cargo_local"
}
trap remove EXIT
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$cargo_local"

rust_cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
python_cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/python"
mkdir -p "$rust_cache/registry" "$rust_cache/target" "$python_cache"

neo4j_image="$(sh "$neo4j_image_script")"
neo4j_memory="$(scripts/launcher-memory.sh graph neo4j)"
echo "Neo4j: $neo4j_image, in $neo4j_memory"
password="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
docker network create "$network" >/dev/null

# start_neo4j <name>: a Neo4j as the launcher runs one, its NEO4J_AUTH handed
# from this process's environment, not written on the command line.
start_neo4j() {
  NEO4J_AUTH="neo4j/$password" docker run --detach --name "$1" --network "$network" \
    --memory "$neo4j_memory" \
    --env NEO4J_ACCEPT_LICENSE_AGREEMENT=yes --env NEO4J_AUTH \
    "$neo4j_image" >/dev/null
}

# failed <name>: the log of the Neo4j a leg failed against.
failed() {
  echo "The Neo4j's log:" >&2
  docker logs --tail 200 "$1" >&2 2>&1 || true
}

# Within three minutes of starting, as the launcher waits for one, or the
# leg fails.
wait_for_neo4j='
  tries=0
  until curl -fs -o /dev/null "http://$NEO4J_HOST:7474/"; do
    tries=$((tries + 1))
    if [ "$tries" -ge 180 ]; then
      echo "Neo4j at $NEO4J_HOST did not answer on its HTTP port within three minutes" >&2
      exit 1
    fi
    sleep 1
  done'

status=0

echo "==> The Rust store and reader"
start_neo4j "$rust_neo4j"
NEO4J_PASSWORD="$password" docker run --rm --name "$cargo" --network "$network" --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$cargo_local:/sdk/cargo-local:ro" \
  --volume "$rust_cache/registry:/usr/local/cargo/registry" \
  --volume "$rust_cache/target:/target" \
  --env CARGO_TARGET_DIR=/target \
  --env CARGO_INCREMENTAL=0 \
  --env NEO4J_HOST="$rust_neo4j" \
  --env NEO4J_PASSWORD \
  "rust:$RUST_TOOLCHAIN-bookworm" \
  bash -euc '
    mkdir /tmp/images
    tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
      | tar -C /tmp/images -xf -
    cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
    '"$wait_for_neo4j"'
    cd /tmp/images/packages/rust
    printf "%s\n" "$NEO4J_PASSWORD" \
      | cargo run -p xynolog-graph-drivers --example neo4j_live --locked -- \
          "bolt://$NEO4J_HOST:7687" "http://$NEO4J_HOST:7474"' \
  || { status=1; failed "$rust_neo4j"; }
docker rm --force "$rust_neo4j" >/dev/null

echo "==> The Python reader"
start_neo4j "$python_neo4j"
NEO4J_PASSWORD="$password" docker run --rm --name "$python" --network "$network" --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$ROOT/$staged/python:/sdk/python:ro" \
  --volume "$python_cache:/uv-cache" \
  --env UV_CACHE_DIR=/uv-cache \
  --env UV_PYTHON_DOWNLOADS=never \
  --env NEO4J_HOST="$python_neo4j" \
  --env NEO4J_PASSWORD \
  xynolog-images-python-checks \
  bash -euc '
    mkdir /tmp/images
    tar -C /source --exclude=.git --exclude=.claude --exclude=.local --exclude=.venv --exclude=node_modules -cf - . \
      | tar -C /tmp/images -xf -
    mkdir -p /tmp/images/.local/sdk-artifacts/current
    cp -a /sdk/python /tmp/images/.local/sdk-artifacts/current/python
    cd /tmp/images/shared/python/graph
    uv sync --locked --quiet
    '"$wait_for_neo4j"'
    uv run --no-sync pytest tests/neo4j_live.py' \
  || { status=1; failed "$python_neo4j"; }

exit "$status"
