#!/usr/bin/env bash
# engine-image-contexts.sh [<argument>=<reference> ...] — the buildx flags, on
# one line, that hand a build on GitHub Actions the images built once
# (ci-images.json) among its build arguments, from Docker's own store.
#
# The builder docker/setup-buildx-action starts is a container, which reads a
# FROM at its registry and not in Docker's store. ghcr.io has no image of a
# change that main has not published yet, so a build that names one would find
# nothing there. Each is written out of the store as an OCI layout, once a
# job, and the build reads the FROM that names it there.
set -euo pipefail

flags=()
for argument in "$@"; do
  reference="${argument#*=}"
  [[ "$reference" == ghcr.io/xynolog/ci-images:* ]] || continue
  layout="$RUNNER_TEMP/ci-images/${reference##*:}"
  if [[ ! -d "$layout" ]]; then
    mkdir -p "$layout.partial"
    docker save "$reference" | tar -xf - -C "$layout.partial"
    mv "$layout.partial" "$layout"
  fi
  digest="$(jq -er 'if (.manifests | length) == 1 then .manifests[0].digest else error("not one image") end' "$layout/index.json")"
  flags+=(--build-context "$reference=oci-layout://$layout@$digest")
done
echo "${flags[*]}"
