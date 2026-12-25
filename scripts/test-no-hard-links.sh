#!/usr/bin/env bash
# test-no-hard-links.sh — the Archivist stores a file where a file system has no
# hard links (`make test-no-hard-links`): its storing tests
# (archivist/src/content/tests/storing.rs), run on a FAT file system.
#
# 1. The file system: made in a file of the run's own, and mounted for it, which
#    takes Linux and root. The run fails if a hard link can be made there, as it
#    would then show nothing.
# 2. The tests, built and run in the toolchain's container with their temporary
#    directories there: on a copy of the checkout, against the SDK's crates from
#    the SDK artifact bundle and the Protocol it was built from, with cargo's
#    registry and target directory under the XDG cache's xynolog-images/rust, as
#    scripts/test-rust.sh builds the workspace. The run fails if none ran.
# 3. The container is removed by name, and the file system unmounted and
#    removed, when the run ends, however it ends.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
source "$ROOT/scripts/ci-image.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker && "$(uname -s)" == Linux ]] || {
  echo "test-no-hard-links.sh runs on Docker on Linux, as CI does, and mounts a file system there for the container; here it is $RT on $(uname -s)" >&2
  exit 2
}
toolchain_image="$(ci_image copy rust)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bash "$ROOT/build-tools/checkout-protocol.sh" "$bundle" "$ROOT/protocol"

cargo="xynolog-no-hard-links-cargo-$$"
work="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-no-hard-links.XXXXXX")"
remove() {
  docker rm --force "$cargo" >/dev/null 2>&1 || true
  if mountpoint -q "$work/fat"; then sudo umount "$work/fat"; fi
  rm -rf "$work"
}
trap remove EXIT
mkdir "$work/cargo-local" "$work/fat"
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$work/cargo-local"

truncate -s 64M "$work/fat.img"
sudo mkfs.vfat "$work/fat.img"
sudo mount -o "loop,uid=$(id -u)" "$work/fat.img" "$work/fat"
echo "a file" >"$work/fat/file"
if ln "$work/fat/file" "$work/fat/link"; then
  echo "A hard link was made on the file system this run is to have none on" >&2
  exit 1
fi

cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
mkdir -p "$cache/registry" "$cache/target"

docker run --rm --name "$cargo" --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$work/cargo-local:/sdk/cargo-local:ro" \
  --volume "$work/fat:/fat" \
  --volume "$cache/registry:/usr/local/cargo/registry" \
  --volume "$cache/target:/target" \
  --env CARGO_TARGET_DIR=/target \
  --env CARGO_INCREMENTAL=0 \
  "$toolchain_image" \
  bash -euo pipefail -c '
    mkdir /tmp/images
    tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
      | tar -C /tmp/images -xf -
    cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
    cd /tmp/images/packages/rust
    cargo test -p xynolog-archivist --locked --no-run
    TMPDIR=/fat cargo test -p xynolog-archivist --locked -- content::tests::storing:: | tee /tmp/ran
    grep -q "^test content::tests::storing::.* ok$" /tmp/ran'
