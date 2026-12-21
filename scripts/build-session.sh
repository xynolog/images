#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

# The Makefile's groups: which images there are, and each one's SDK language.
rust_images="$(scripts/image-groups.sh RUST_IMAGES)"
typescript_images="$(scripts/image-groups.sh TYPESCRIPT_IMAGES)"
every_image="$(scripts/image-groups.sh IMAGE_NAMES)"

usage() {
  echo "Usage: $0 [all|${every_image// /|}] ..." >&2
  exit 2
}

# language_of <image>: the SDK language of the group that names it.
language_of() {
  if [[ " $rust_images " == *" $1 "* ]]; then echo rust
  elif [[ " $typescript_images " == *" $1 "* ]]; then echo typescript
  else usage
  fi
}

if [[ $# -eq 0 ]]; then set -- all; fi
if [[ "$1" == all ]]; then
  [[ $# -eq 1 ]] || usage
  read -r -a every <<< "$every_image"
  set -- "${every[@]}"
fi

source "$REPO_ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
VERSION="$(python3 -c 'import json; print(json.load(open("version.json"))["version"])')"

languages=()
for service in "$@"; do
  language="$(language_of "$service")"
  languages+=("$language")
done
languages_csv="$(printf '%s\n' "${languages[@]}" | sort -u | paste -sd, -)"
IFS=, read -r -a selected_languages <<< "$languages_csv"
bundle="$(bash "$REPO_ROOT/build-tools/prepare-sdk-artifacts.sh" "${selected_languages[@]}")"
bundle_id="$(SDK_ARTIFACTS="$bundle" bash "$REPO_ROOT/scripts/stage-sdk-artifacts.sh" "${selected_languages[@]}")"
bundle_dir=".local/sdk-artifacts/$bundle_id"

for service in "$@"; do
  language="$(language_of "$service")"
  case "$language" in
    rust)
      # The images the Dockerfile is built from, each an argument of it.
      printed="$(python3 scripts/image_arguments.py built "$service")"
      images=()
      while IFS= read -r argument; do images+=("$argument"); done <<< "$printed"
      args=(--build-arg "SDK_ARTIFACT_BUNDLE=$bundle_id")
      for argument in "${images[@]}"; do args+=(--build-arg "$argument"); done
      # A runner starts with an empty build cache, so on GitHub Actions the Rust
      # images' layers, the compiled dependencies among them, come from
      # GitHub's cache, and a run on main puts them there (gha-cache.sh;
      # buildx exports only after a build that succeeds). The workflow exposes
      # the runtime token buildx's gha cache needs. The images whose builder
      # stage is the same text (lint:rust-images) share a scope, named for that
      # text: an export replaces its scope's index, so two builders in one
      # scope would each drop the other's layers. The builder there reads the
      # images built once from what engine-image-contexts.sh hands it.
      if [[ "${GITHUB_ACTIONS:-}" == true && "$RT" == docker ]]; then
        scope="$(scripts/rust-builder.sh "$service")"
        read -r -a cache <<< "$(scripts/gha-cache.sh "$scope")"
        printed="$(scripts/engine-image-contexts.sh "${images[@]}")"
        read -r -a contexts <<< "$printed"
        args+=("${cache[@]}" "${contexts[@]}")
      fi
      ;;
    typescript)
      bash "$REPO_ROOT/scripts/build-browser-package.sh" "$REPO_ROOT/$bundle_dir"
      args=(--build-arg "XYNOLOG_BROWSER_VERSION=$VERSION" --build-arg "BROWSER_PACKAGE_DIR=.local/browser-package")
      ;;
  esac
  tag="$(scripts/local-image.sh "$service")"
  echo "Building $tag using $RT"
  "$RT" build "${args[@]}" --file "$service/Dockerfile" --tag "$tag" .
done

echo "Built image version $VERSION locally. No image was pushed."
