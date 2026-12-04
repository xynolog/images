#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$ROOT"
[[ -n "${SDK_ARTIFACTS:-}" && -f "$SDK_ARTIFACTS/artifacts.json" ]] || {
  echo 'Set SDK_ARTIFACTS to a verified SDK artifact bundle.' >&2
  exit 2
}
[[ $# -gt 0 ]] || { echo 'Usage: stage-sdk-artifacts.sh <language>...' >&2; exit 2; }

# Verified against the SDK commit upstream.lock.json names, and the Protocol that SDK pins.
bundle="$(bash build-tools/prepare-sdk-artifacts.sh "$@")"
bash build-tools/checkout-protocol.sh "$bundle" protocol

bundle_id="$(basename "$bundle")"
bundle_dir=".local/sdk-artifacts/$bundle_id"
mkdir -p "$bundle_dir"
bundle_path="$(cd "$bundle" && pwd -P)"
stage_path="$(cd "$bundle_dir" && pwd -P)"
if [[ "$bundle_path" != "$stage_path" ]]; then
  cp -a "$bundle/." "$bundle_dir/"
fi
current_link=".local/sdk-artifacts/current"
if [[ -e "$current_link" && ! -L "$current_link" ]]; then
  echo "Refusing to replace non-symlink SDK artifact path: $current_link" >&2
  exit 2
fi
ln -sfn "$bundle_id" "$current_link"
if [[ " $* " == *" python "* ]]; then
  python3 - "$bundle_dir/python" <<'PY'
import pathlib
import sys
import tarfile

directory = pathlib.Path(sys.argv[1])
sdists = sorted(directory.glob("xynolog-*.tar.gz"))
if len(sdists) != 1:
    raise SystemExit(f"Expected one Xynolog Python source distribution in {directory}, found {len(sdists)}")
with tarfile.open(sdists[0], "r:gz") as archive:
    manifests = [member for member in archive.getmembers() if member.isfile() and member.name.endswith("/pyproject.toml")]
    if len(manifests) != 1:
        raise SystemExit(f"Expected one SDK pyproject.toml in {sdists[0]}, found {len(manifests)}")
    source = archive.extractfile(manifests[0])
    if source is None:
        raise SystemExit(f"Could not read SDK manifest from {sdists[0]}")
    destination = directory / "sdk-manifest" / "pyproject.toml"
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_bytes(source.read())
PY
fi
if [[ " $* " == *" rust "* ]]; then
  python3 scripts/prepare-rust-sdk-artifacts.py "$bundle_dir" "$bundle_dir/cargo-local"
fi
printf '%s\n' "$bundle_id"
