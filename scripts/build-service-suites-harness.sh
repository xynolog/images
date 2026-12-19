#!/usr/bin/env bash
# build-service-suites-harness.sh [suite ...] — builds Protocol's conformance
# harness for the service suites (run-service-suites.sh), every suite's with
# none named: on each Alpine release the suites' images are built on
# (tests/service-suites/harness.Dockerfile), into
# .local/service-suites/harness-<release>. Protocol is the commit the SDK
# bundle was built from.
#
# The release is read from the image a service's Dockerfile builds its own
# FROM, so the harness needs none of the services' images and CI builds it
# beside them. run-service-suites.sh reads the release from the built image,
# and refuses a harness for another.
#
# On GitHub Actions the layers come from GitHub's cache, and a run on main
# puts them there (gha-cache.sh).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "build-service-suites-harness.sh runs on Docker, as CI does: it exports a build's files; the runtime here is $RT" >&2
  exit 2
}

if (($# == 0)); then
  read -r -a every < <(scripts/run-service-suites.sh --list | paste -sd ' ' -)
  set -- "${every[@]}"
fi

bundle="$(bash build-tools/prepare-sdk-artifacts.sh python)"
bundle_id="$(SDK_ARTIFACTS="$bundle" bash scripts/stage-sdk-artifacts.sh python)"
python_floor="$(shared/python/python-floor.sh ".local/sdk-artifacts/$bundle_id")"

work=.local/service-suites
rm -rf "$work"
mkdir -p "$work"
releases=()
for suite in "$@"; do
  base="$(python3 scripts/image_command.py base "$suite")"
  release="$(scripts/alpine-release.sh "${base//'${PYTHON_FLOOR}'/$python_floor}")"
  echo "The $suite image is built on $base, on Alpine $release"
  releases+=("$release")
done

for release in $(printf '%s\n' "${releases[@]}" | sort -u); do
  harness_cache=()
  if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
    read -r -a harness_cache <<< "$(scripts/gha-cache.sh "service-suites-harness-$release")"
  fi
  docker build ${harness_cache[@]+"${harness_cache[@]}"} --output "type=local,dest=$work/harness-$release" \
    --build-arg "ALPINE_RELEASE=$release" \
    --file tests/service-suites/harness.Dockerfile .
done
