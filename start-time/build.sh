#!/usr/bin/env bash
# build.sh OUT NAME=COMMIT ...: the Archivist of each commit, built for release
# as its image is, in the toolchain's container, against the SDK's crates from
# the bundle. Each is OUT/NAME.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/scripts/ci-image.sh"
RT=docker
out="$(mkdir -p "$1" && cd "$1" && pwd -P)"
toolchain_image="$(ci_image copy rust)"
bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bash "$ROOT/build-tools/checkout-protocol.sh" "$bundle" "$ROOT/protocol"
work="$(mktemp -d)"
mkdir "$work/cargo-local"
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$work/cargo-local"
mkdir "$work/sources"
for built in "${@:2}"; do
  mkdir "$work/sources/${built%%=*}"
  git archive "${built#*=}" | tar -C "$work/sources/${built%%=*}" -xf -
  cp -R "$ROOT/protocol" "$work/sources/${built%%=*}/"
done
"$RT" run --rm --volume "$work/sources:/sources:ro" --volume "$work/cargo-local:/sdk/cargo-local:ro" --volume "$out:/out" \
  --env CARGO_TARGET_DIR=/target "$toolchain_image" bash -euo pipefail -c '
    cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
    for name in $(ls /sources); do
      rm -rf /tmp/images
      cp -r "/sources/$name" /tmp/images
      cd /tmp/images/packages/rust
      cargo build --release --locked -p xynolog-archivist
      install -m 0755 /target/release/xynolog-archivist "/out/$name"
      sha256sum "/out/$name"
    done'
