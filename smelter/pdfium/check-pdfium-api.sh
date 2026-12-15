#!/bin/sh
# check-pdfium-api.sh — pdfium-render's API is the one the pinned PDFium has.
#
# pdfium-render binds one version of PDFium's API, chosen by one of its
# pdfium_<n> features, n a Chromium build. pdfium.json pins a build and names
# the feature it pairs with: the newest pdfium_<n> pdfium-render offers with no
# n above the build. This holds the pin's feature to that rule, and to the one
# feature cargo resolves for pdfium-render in the workspace (Cargo.toml's).
# A bump of either is checked against the other.
#
# Run where cargo and jq are, from anywhere: scripts/test-rust.sh runs it in
# its Alpine container.
set -eu
here="$(cd "$(dirname "$0")" && pwd -P)"
pin="$here/pdfium.json"

build="$(jq -er .build "$pin")"
api="$(jq -er .api "$pin")"
metadata="$(cargo metadata --locked --format-version 1 --manifest-path "$here/../../packages/rust/Cargo.toml")"
offered="$(printf '%s' "$metadata" | jq -r '.packages[] | select(.name == "pdfium-render") | .features | keys[] | select(test("^pdfium_[0-9]+$"))')"
resolved="$(printf '%s' "$metadata" | jq -r '.resolve.nodes[] | select(.id | test("#pdfium-render@")) | .features[] | select(test("^pdfium_[0-9]+$"))')"
newest="$(printf '%s\n' "$offered" | sed 's/^pdfium_//' | awk -v build="$build" '$1 <= build' | sort -n | tail -n 1)"

status=0
if [ -z "$offered" ]; then
  echo "pdfium-render offers no pdfium_<n> feature: this check can no longer see its APIs" >&2
  status=1
fi
if [ "pdfium_$newest" != "$api" ]; then
  echo "pdfium.json pairs build $build with $api, and the newest API pdfium-render offers for it is pdfium_$newest" >&2
  status=1
fi
if [ "$resolved" != "$api" ]; then
  echo "pdfium.json names $api, and cargo resolves pdfium-render with: $(printf '%s' "$resolved" | tr '\n' ' ')" >&2
  status=1
fi
exit "$status"
