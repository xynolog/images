#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/build-tools/container-runtime.sh"
runtime="$(detect_container_runtime)"
images="$("$ROOT/scripts/image-groups.sh" IMAGE_NAMES)"
for name in $images; do
  "$runtime" image rm "$("$ROOT/scripts/local-image.sh" "$name")" >/dev/null 2>&1 || true
done
