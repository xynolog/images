#!/usr/bin/env bash
# test-janusgraph-live.sh — the graph's JanusGraph store held against a real
# JanusGraph (`make test-janusgraph-live`): packages/rust/graph-drivers'
# examples/janusgraph_live.rs.
#
# 1. The example, built with the drivers' default features in the
#    toolchain's container (rust:<channel>-bookworm): on a copy of the
#    checkout, against the SDK's crates from the SDK artifact bundle and the
#    Protocol it was built from, with cargo's registry and target directory
#    under the XDG cache's xynolog-images/rust, as scripts/test-rust.sh
#    builds the workspace. It is built before any JanusGraph starts, so the
#    build and the servers never take memory at once.
# 2. Two JanusGraphs, each the image pinned below by its digest, as shipped
#    but for its channelizer, which serves Gremlin over HTTP, as Protocol's
#    JanusGraphConfig says the server must: one the checks write to, and one
#    that holds nothing until the check of a JanusGraph that holds data
#    without the store's indexes writes to it. No launcher runs a JanusGraph,
#    so neither has a launcher's memory. Each is given a heap of 1 GB: the
#    image's is 4 GB, two of which are more than a laptop's Docker holds, and
#    the graph the checks write is small.
# 3. The example runs in the toolchain's container on a network of the
#    run's own, once both answer a statement, within three minutes of
#    starting. It is told each one's address. A JanusGraph's log is printed
#    when the example fails. Every container and the network are removed by
#    name when the run ends, however it ends.
set -euo pipefail

# The one JanusGraph images runs, by its digest: JanusGraph 1.2.0, with
# TinkerPop 3.8.
JANUSGRAPH_IMAGE=janusgraph/janusgraph:1.2.0@sha256:de20eecf766f639ed31c5c3d6c18e0f82669b83d9ec91f477935643eb7ea2b65

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "test-janusgraph-live.sh runs on Docker, as CI does, and reaches its JanusGraphs by name on a network of the run's own; the runtime here is $RT" >&2
  exit 2
}
RUST_TOOLCHAIN="$(packages/rust/scripts/rust-toolchain.sh)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bash "$ROOT/build-tools/checkout-protocol.sh" "$bundle" "$ROOT/protocol"

network="xynolog-janusgraph-live-$$"
janusgraph="xynolog-janusgraph-live-$$"
holding="xynolog-janusgraph-live-holding-$$"
cargo="xynolog-janusgraph-live-cargo-$$"
cargo_local="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-rust-sdk.XXXXXX")"
remove() {
  docker rm --force "$cargo" "$janusgraph" "$holding" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
  rm -rf "$cargo_local"
}
trap remove EXIT
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$cargo_local"

rust_cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
mkdir -p "$rust_cache/registry" "$rust_cache/target"

# toolchain <script>: <script>, in the toolchain's container, in
# packages/rust of a copy of the checkout, on the run's network.
toolchain() {
  docker run --rm --name "$cargo" --network "$network" --memory 6g \
    --volume "$ROOT:/source:ro" \
    --volume "$cargo_local:/sdk/cargo-local:ro" \
    --volume "$rust_cache/registry:/usr/local/cargo/registry" \
    --volume "$rust_cache/target:/target" \
    --env CARGO_TARGET_DIR=/target \
    --env CARGO_INCREMENTAL=0 \
    "rust:$RUST_TOOLCHAIN-bookworm" \
    bash -euc '
      mkdir /tmp/images
      tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
        | tar -C /tmp/images -xf -
      cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
      cd /tmp/images/packages/rust
      '"$1"
}

docker network create "$network" >/dev/null

echo "==> The example, built"
toolchain 'cargo build -p xynolog-graph-drivers --example janusgraph_live --locked'

echo "==> Two JanusGraphs: $JANUSGRAPH_IMAGE"
for name in "$janusgraph" "$holding"; do
  docker run --detach --name "$name" --network "$network" \
    --env gremlinserver.channelizer=org.apache.tinkerpop.gremlin.server.channel.HttpChannelizer \
    --env JAVA_OPTIONS="-Xms256m -Xmx1g" \
    "$JANUSGRAPH_IMAGE" >/dev/null
done

echo "==> The JanusGraph store and reader"
status=0
toolchain '
  for host in '"$janusgraph"' '"$holding"'; do
    tries=0
    until curl -fs -o /dev/null -H "Content-Type: application/json" \
        -d "{\"gremlin\":\"g.inject(0)\",\"language\":\"gremlin-lang\"}" "http://$host:8182/gremlin"; do
      tries=$((tries + 1))
      if [ "$tries" -ge 180 ]; then
        echo "JanusGraph at $host did not answer a statement within three minutes" >&2
        exit 1
      fi
      sleep 1
    done
  done
  cargo run -p xynolog-graph-drivers --example janusgraph_live --locked -- \
    '"$janusgraph"':8182 '"$holding"':8182' \
  || {
    status=1
    for name in "$janusgraph" "$holding"; do
      echo "The log of $name:" >&2
      docker logs --tail 200 "$name" >&2 2>&1 || true
    done
  }

exit "$status"
