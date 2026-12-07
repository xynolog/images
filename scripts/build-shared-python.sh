#!/usr/bin/env bash
# build-shared-python.sh [--ensure] — the shared Python distributions
# (shared/python/*), built in a container into the XDG cache and staged at
# .local/shared-python-packages, where the Python images' Dockerfiles copy them
# from. The local build and the image publish workflow both run it. --ensure
# builds only when the shared sources changed since the last build.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
source "$ROOT/build-tools/container-runtime.sh"
RUNTIME="$(detect_container_runtime)"
STATE_ROOT="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/local"
OUTPUT="$STATE_ROOT/python/packages"
MANIFEST="$STATE_ROOT/python/source.sha256"
STAGING="$ROOT/.local/shared-python-packages"
PACKAGES=(graph vectors inference service)

source_hash() {
  find "${PACKAGES[@]/#/$ROOT/shared/python/}" -type f \
    ! -path '*/__pycache__/*' ! -name '*.pyc' -print0 |
    sort -z |
    xargs -0 shasum -a 256 |
    shasum -a 256 | awk '{print $1}'
}

stage() {
  rm -rf "$STAGING"
  mkdir -p "$STAGING"
  cp "$OUTPUT"/*.whl "$STAGING/"
  printf 'Staged for the Python images under:\n  %s\n' "$STAGING"
}

current_hash="$(source_hash)"
if [[ "${1:-}" == --ensure ]]; then
  fresh=true
  [[ -f "$MANIFEST" && "$(cat "$MANIFEST")" == "$current_hash" ]] || fresh=false
  shopt -s nullglob
  for package in "${PACKAGES[@]}"; do
    wheels=("$OUTPUT/xynolog_${package}-"*.whl)
    (( ${#wheels[@]} == 1 )) || fresh=false
  done
  if [[ "$fresh" == true ]]; then
    printf 'Shared Python distributions are current:\n  %s\n' "$OUTPUT"
    stage
    exit 0
  fi
elif [[ $# -ne 0 ]]; then
  echo "Usage: $0 [--ensure]" >&2
  exit 2
fi

# The uv release the Python images build with: their uv image's tag.
uv_image="$("$ROOT/scripts/tool-image.sh" uv)"
uv_version="${uv_image##*:}"
[[ "$uv_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  echo "build-shared-python.sh: $uv_image is tagged with no uv release" >&2
  exit 1
}

mkdir -p "$OUTPUT"
for package in "${PACKAGES[@]}"; do
  rm -f "$OUTPUT/xynolog_${package}-"*.tar.gz "$OUTPUT/xynolog_${package}-"*.whl
done

printf '==> Building shared Python distributions with uv %s\n' "$uv_version"
"$RUNTIME" run --rm \
  --volume "$ROOT:/workspace:ro" \
  --volume "$OUTPUT:/artifacts" \
  --workdir /workspace \
  python:3.12-slim sh -euc '
    python -m pip install --disable-pip-version-check --no-cache-dir --root-user-action=ignore "uv==$1"
    for package in graph vectors inference service; do
      echo "==> Building shared Python package: $package"
      cd "/workspace/shared/python/$package"
      uv build --out-dir /artifacts
    done
  ' sh "$uv_version"

printf '\nShared Python distributions are under:\n  %s\n' "$OUTPUT"
printf '%s\n' "$current_hash" > "$MANIFEST"
stage
