#!/usr/bin/env bash
# build-service-suites-harness.sh — builds Protocol's conformance harness for
# the service suites (run-service-suites.sh), on the Alpine release the
# services' images are built on (tests/service-suites/harness.Dockerfile), into
# .local/service-suites/harness-<release>. Protocol is the commit the SDK
# bundle was built from.
#
# The release is the toolchain's (harness-toolchain.Dockerfile), which
# ci-images.json builds from the Alpine it builds the services' runtime images
# from. So the harness needs none of the services' images, and CI builds it
# beside them. run-service-suites.sh reads the release from the built image,
# and refuses a harness for another.
#
# On GitHub Actions the layers come from GitHub's cache, and a run on main
# puts them there (gha-cache.sh).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
source "$ROOT/scripts/ci-image.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "build-service-suites-harness.sh runs on Docker, as CI does: it exports a build's files; the runtime here is $RT" >&2
  exit 2
}
(($# == 0)) || { echo "Usage: $0" >&2; exit 2; }

bundle="$(bash build-tools/prepare-sdk-artifacts.sh rust)"
bash build-tools/checkout-protocol.sh "$bundle" protocol

toolchain="HARNESS_TOOLCHAIN_IMAGE=$(ci_image built harness-toolchain)"
release="$(scripts/alpine-release.sh "${toolchain#*=}")"
echo "The harness is built on Alpine $release"

work=.local/service-suites
rm -rf "$work"
mkdir -p "$work"
on_actions=()
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
  cache="$(scripts/gha-cache.sh "service-suites-harness-$release")"
  contexts="$(scripts/engine-image-contexts.sh "$toolchain")"
  read -r -a on_actions <<< "$cache $contexts"
fi
docker build ${on_actions[@]+"${on_actions[@]}"} --output "type=local,dest=$work/harness-$release" \
  --build-arg "$toolchain" \
  --file tests/service-suites/harness.Dockerfile .
