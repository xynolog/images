#!/usr/bin/env bash
# python-checks-image.sh — builds the container Python's checks run in,
# tagged xynolog-images-python-checks (scripts/python-checks.Dockerfile), and
# prints where it staged the SDK's Python artifacts, relative to the
# checkout: the directory whose `python` the container is handed as
# /sdk/python.
#
# The container's arguments are derived, never defaulted: the oldest Python
# the pinned SDK wheel supports (shared/python/python-floor.sh), and uv and
# typst from the images the Python images take them from
# (scripts/tool-image.sh). The SDK is the wheel and its manifest from the SDK
# artifact bundle, staged as the Python images stage it
# (scripts/stage-sdk-artifacts.sh).
#
# What runs Python's checks builds the container here, so it is built in one
# place and one way: scripts/test-python.sh and scripts/test-neo4j-live.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"

uv_image="$(scripts/tool-image.sh uv)"
typst_image="$(scripts/tool-image.sh typst)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" python)"
# Staged as the Python images stage it: the wheel, and the SDK's manifest
# beside it, which the projects' census tests read.
staged=".local/sdk-artifacts/$(SDK_ARTIFACTS="$bundle" bash scripts/stage-sdk-artifacts.sh python)"
python_floor="$(shared/python/python-floor.sh "$staged")"

# What the build says goes where its caller reads no answer.
"$RT" build \
  --build-arg "PYTHON_FLOOR=$python_floor" \
  --build-arg "UV_IMAGE=$uv_image" \
  --build-arg "TYPST_IMAGE=$typst_image" \
  --tag xynolog-images-python-checks \
  --file scripts/python-checks.Dockerfile scripts >&2

echo "$staged"
