#!/usr/bin/env bash
# alpine-release.sh <image> — the major and minor version of the Alpine
# release an image is built on: the branch whose packages, musl among them,
# the service suites' harness for it is built from. In Docker, which pulls an
# image its store lacks.
set -euo pipefail

[[ $# -eq 1 ]] || { echo "Usage: $0 <image>" >&2; exit 2; }
release="$(docker run --rm --entrypoint cat "$1" /etc/alpine-release)"
release="${release%.*}"
[[ "$release" =~ ^[0-9]+\.[0-9]+$ ]] || {
  echo "$1's /etc/alpine-release names no Alpine release the harness can be built on: $release" >&2
  exit 1
}
echo "$release"
