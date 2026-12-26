#!/usr/bin/env bash
# rust-builder.sh <image> — names the builder stage a Rust image's Dockerfile
# has, by its text: the images whose builders are the same text
# (check-rust-images.mjs) share one compile, so they share a scope in GitHub's
# cache (build-session.sh) and a job in CI (image-build-groups.sh).
set -euo pipefail

[[ $# -eq 1 ]] || { echo "Usage: $0 <image>" >&2; exit 2; }
dockerfile="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)/$1/Dockerfile"
grep -q '^FROM .* AS builder$' "$dockerfile" || { echo "$dockerfile has no builder stage" >&2; exit 1; }
echo "rust-builder-$(awk '/^FROM /{ inside = / AS builder$/ } inside' "$dockerfile" | sha256sum | cut -c1-12)"
