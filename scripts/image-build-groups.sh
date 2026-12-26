#!/usr/bin/env bash
# image-build-groups.sh — the jobs CI builds the images in, as its matrix: a
# JSON list of {"name", "images"}.
#
# The images whose builders are the same text share one compile
# (rust-builder.sh), so they are built in one job.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
images="$(scripts/image-names.sh)"
for image in $images; do
  builder="$(scripts/rust-builder.sh "$image")"
  echo "$builder $image"
done | jq -Rnc '[inputs / " "] | group_by(.[0]) | map(map(.[1]) | {name: join(", "), images: join(" ")})'
