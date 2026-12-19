#!/usr/bin/env bash
# list-image-crates.sh <directory>: what scripts/check-image-crates.mjs reads
# of the crates each Rust service image's binaries link, written into
# <directory>, which is made:
#
#   metadata.json                     every package cargo resolves
#   linked-<service>-<target>.txt     the crates of each binary the image's
#                                     Dockerfile builds, on each platform the
#                                     images are built for
#
# A binary links what the build that compiled it links. The images' Dockerfiles
# compile several services' binaries in one build, so that the images share
# it, and there a feature one service asks of a crate is turned on in all of
# them, with the crates that feature brings. So each listing is cargo's own
# answer, `cargo tree`, for the packages the Dockerfile builds together, as
# its `cargo auditable build` lines name them, and not for a binary alone. It
# is over normal dependencies: a procedural macro runs when a binary is
# compiled and ships nothing, and build scripts' and tests' dependencies are
# not normal ones. A listing has a tree for each package built, its lines'
# depths before them and no subtree left out (--no-dedupe), so that what one
# binary links is read from its own.
#
# It runs cargo, in the workspace's toolchain, with the SDK's crates staged
# (scripts/prepare-rust-sdk-artifacts.py).
set -euo pipefail

[[ $# -eq 1 ]] || { echo "Usage: scripts/list-image-crates.sh <directory>" >&2; exit 2; }
mkdir -p "$1"
directory="$(cd "$1" && pwd -P)"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$root/packages/rust"

cargo metadata --format-version 1 --locked > "$directory/metadata.json"

build='cargo auditable build --release --locked'
for dockerfile in "$root"/*/Dockerfile; do
  grep -q "$build" "$dockerfile" || continue
  service="$(basename "$(dirname "$dockerfile")")"
  # Each build's `-p <package>` arguments, a build a line.
  builds="$(grep -oE "$build( -p [a-z-]+)+" "$dockerfile" | sed "s/^$build //")"
  for target in x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
    while read -ra packages; do
      cargo tree --locked "${packages[@]}" -e normal,no-proc-macro --target "$target" \
        --no-dedupe --prefix depth --format ' {p}'
    done <<<"$builds" > "$directory/linked-$service-$target.txt"
  done
done
