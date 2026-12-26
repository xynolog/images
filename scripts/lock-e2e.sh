#!/usr/bin/env bash
# lock-e2e.sh — writes e2e/package-lock.json for the SDK artifact bundle's npm
# packages (`make lock-e2e`), in the Node container check-e2e.sh checks it in.
# It is needed when a move of the SDK pin changes what the SDK requires of other
# packages, and `make check-e2e` says so.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" typescript)"

source "$ROOT/build-tools/container-runtime.sh"
source "$ROOT/scripts/ci-image.sh"
RUNTIME="$(detect_container_runtime)"
node_image="$(ci_image copy node)"
"$RUNTIME" run --rm --memory 6g \
  --volume "$ROOT:/source" \
  --volume "$bundle:/sdk-bundle:ro" \
  --workdir /tmp \
  "$node_image" bash -euc '
    mkdir e2e
    cp /source/e2e/package.json /source/e2e/package-lock.json e2e/
    python3 /source/e2e/scripts/stage-sdk.py /sdk-bundle e2e
    cd e2e
    node /source/e2e/scripts/lock-sdk.mjs
    cat package-lock.json > /source/e2e/package-lock.json'
