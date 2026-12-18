#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

# The Makefile's groups: which images there are, and each one's SDK language.
rust_images="$(scripts/image-groups.sh RUST_IMAGES)"
typescript_images="$(scripts/image-groups.sh TYPESCRIPT_IMAGES)"
python_images="$(scripts/image-groups.sh PYTHON_IMAGES)"
every_image="$(scripts/image-groups.sh IMAGE_NAMES)"

usage() {
  echo "Usage: $0 [all|${every_image// /|}] ..." >&2
  exit 2
}

# language_of <image>: the SDK language of the group that names it.
language_of() {
  if [[ " $rust_images " == *" $1 "* ]]; then echo rust
  elif [[ " $typescript_images " == *" $1 "* ]]; then echo typescript
  elif [[ " $python_images " == *" $1 "* ]]; then echo python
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
RUST_TOOLCHAIN="$(packages/rust/scripts/rust-toolchain.sh)"
VERSION="$(python3 -c 'import json; print(json.load(open("version.json"))["version"])')"

languages=()
for service in "$@"; do
  language="$(language_of "$service")"
  languages+=("$language")
done
languages_csv="$(printf '%s\n' "${languages[@]}" | sort -u | paste -sd, -)"
if [[ ",$languages_csv," == *,python,* ]]; then
  bash "$REPO_ROOT/scripts/build-shared-python.sh" --ensure
fi
IFS=, read -r -a selected_languages <<< "$languages_csv"
bundle="$(bash "$REPO_ROOT/build-tools/prepare-sdk-artifacts.sh" "${selected_languages[@]}")"
bundle_id="$(SDK_ARTIFACTS="$bundle" bash "$REPO_ROOT/scripts/stage-sdk-artifacts.sh" "${selected_languages[@]}")"
bundle_dir=".local/sdk-artifacts/$bundle_id"
if [[ ",$languages_csv," == *,python,* ]]; then
  PYTHON_FLOOR="$(shared/python/python-floor.sh "$bundle_dir")"
fi

for service in "$@"; do
  language="$(language_of "$service")"
  case "$language" in
    rust)
      args=(--build-arg "RUST_TOOLCHAIN=$RUST_TOOLCHAIN" --build-arg "SDK_ARTIFACT_BUNDLE=$bundle_id")
      # A runner starts with an empty build cache, so on GitHub Actions the Rust
      # images' layers, the compiled dependencies among them, come from
      # GitHub's cache, and a run on main puts them there (gha-cache.sh;
      # buildx exports only after a build that succeeds). The workflow exposes
      # the runtime token buildx's gha cache needs. The images whose builder
      # stage is the same text (lint:rust-images) share a scope, named for that
      # text: an export replaces its scope's index, so two builders in one
      # scope would each drop the other's layers.
      if [[ "${GITHUB_ACTIONS:-}" == true && "$RT" == docker ]]; then
        scope="rust-builder-$(awk '/^FROM /{ inside = / AS builder$/ } inside' "$service/Dockerfile" | sha256sum | cut -c1-12)"
        read -r -a cache <<< "$(scripts/gha-cache.sh "$scope")"
        args+=("${cache[@]}")
      fi
      ;;
    python) args=(--build-arg "PYTHON_FLOOR=$PYTHON_FLOOR" --build-arg "SDK_ARTIFACT_BUNDLE=$bundle_id") ;;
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
