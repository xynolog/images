#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

every_image="$(scripts/image-names.sh)"

usage() {
  echo "Usage: $0 [all|${every_image// /|}] ..." >&2
  exit 2
}

if [[ $# -eq 0 ]]; then set -- all; fi
if [[ "$1" == all ]]; then
  [[ $# -eq 1 ]] || usage
  read -r -a every <<< "$every_image"
  set -- "${every[@]}"
fi
for service in "$@"; do
  [[ " $every_image " == *" $service "* ]] || usage
done

source "$REPO_ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
VERSION="$(python3 -c 'import json; print(json.load(open("version.json"))["version"])')"

bundle="$(bash "$REPO_ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bundle_id="$(SDK_ARTIFACTS="$bundle" bash "$REPO_ROOT/scripts/stage-sdk-artifacts.sh")"

for service in "$@"; do
  # The images the Dockerfile is built from, each an argument of it.
  printed="$(python3 scripts/image_arguments.py built "$service")"
  images=()
  while IFS= read -r argument; do images+=("$argument"); done <<< "$printed"
  args=(--build-arg "SDK_ARTIFACT_BUNDLE=$bundle_id")
  for argument in "${images[@]}"; do args+=(--build-arg "$argument"); done
  # A runner starts with an empty build cache, so on GitHub Actions the images'
  # layers, the compiled dependencies among them, come from GitHub's cache, and
  # a run on main puts them there (gha-cache.sh; buildx exports only after a
  # build that succeeds). The workflow exposes the runtime token buildx's gha
  # cache needs. The images whose builder stage is the same text
  # (lint:rust-images) share a scope, named for that text: an export replaces
  # its scope's index, so two builders in one scope would each drop the other's
  # layers. The builder there reads the images built once from what
  # engine-image-contexts.sh hands it.
  if [[ "${GITHUB_ACTIONS:-}" == true && "$RT" == docker ]]; then
    scope="$(scripts/rust-builder.sh "$service")"
    read -r -a cache <<< "$(scripts/gha-cache.sh "$scope")"
    printed="$(scripts/engine-image-contexts.sh "${images[@]}")"
    read -r -a contexts <<< "$printed"
    args+=("${cache[@]}" "${contexts[@]}")
  fi
  tag="$(scripts/local-image.sh "$service")"
  echo "Building $tag using $RT"
  "$RT" build "${args[@]}" --file "$service/Dockerfile" --tag "$tag" .
done

echo "Built image version $VERSION locally. No image was pushed."
