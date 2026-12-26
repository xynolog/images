#!/usr/bin/env bash
# check-e2e.sh — e2e's checks (`make check-e2e`), in a Node container: its lock
# is what the SDK artifact bundle's npm packages need, its specs, fixtures and
# scripts compile against those packages, and its TypeScript and modules are in
# Prettier's format. Every check runs, and the run fails if any did. The specs
# themselves run against a booted stack (`make e2e`), which installs the same
# packages in the same way.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" typescript)"

source "$ROOT/build-tools/container-runtime.sh"
source "$ROOT/scripts/ci-image.sh"
RUNTIME="$(detect_container_runtime)"
node_image="$(ci_image copy node)"
"$RUNTIME" run --rm --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$bundle:/sdk-bundle:ro" \
  --workdir /tmp \
  "$node_image" bash -euc '
    cp -a /source/e2e /tmp/e2e
    python3 /source/e2e/scripts/stage-sdk.py /sdk-bundle /tmp/e2e
    cd /tmp/e2e
    status=0
    node scripts/lock-sdk.mjs
    diff -u /source/e2e/package-lock.json package-lock.json || {
      echo "e2e/package-lock.json is not what the SDK packages of the bundle need: make lock-e2e writes it." >&2
      status=1
    }
    npm ci --no-audit --no-fund --ignore-scripts
    npm run typecheck || status=1
    npm run format:check || status=1
    exit "$status"'
