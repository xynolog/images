#!/usr/bin/env bash
# python-checks-image.sh — builds the container Python's checks run in,
# tagged xynolog-images-python-checks (scripts/python-checks.Dockerfile).
#
# Its Python is derived, never defaulted: the oldest the root project
# supports, its `requires-python` floor, which must be written as
# `>=<major>.<minor>`.
#
# What runs Python's checks builds the container here, so it is built in one
# place and one way: scripts/test-python.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"

python_floor="$(sed -n 's/^requires-python = ">=\([0-9][0-9]*\.[0-9][0-9]*\)"$/\1/p' pyproject.toml)"
case "$python_floor" in
  '' | *"
"*)
    echo "python-checks-image.sh: pyproject.toml states no one requires-python of the form >=<major>.<minor>" >&2
    exit 1
    ;;
esac

# What the build says goes where its caller reads no answer.
"$RT" build \
  --build-arg "PYTHON_FLOOR=$python_floor" \
  --tag xynolog-images-python-checks \
  --file scripts/python-checks.Dockerfile scripts >&2
