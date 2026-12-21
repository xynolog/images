#!/usr/bin/env bash
# test-ollama-live.sh — the Ollama driver held against a real Ollama
# (`make test-ollama-live`): packages/rust/inference-drivers'
# examples/ollama_live.rs, run against the launcher's Ollama and the model the
# launcher gives a new knowledge base.
#
# 1. The example, built in the toolchain's container
#    (rust:<channel>-bookworm): on a copy of the checkout, against the SDK's
#    crates from the SDK artifact bundle and the Protocol it was built from,
#    with cargo's registry and target directory under the XDG cache's
#    xynolog-images/rust, as scripts/test-rust.sh builds the workspace.
# 2. The Ollama: the program of the image cli's ollama-image.sh prints at the
#    commit the cli submodule pins, without the GPUs' libraries
#    (scripts/ollama.Dockerfile), on a network of the run's own, ready when it answers
#    /api/version, as the launcher waits for one: within two minutes, or the
#    run fails. It is given no limit of memory: the launcher's is more than
#    a CI runner has, and would bound nothing.
# 3. The model cli's ollama-model.sh prints at that commit, pulled through
#    /api/pull into the Ollama's container, then loaded once, so that what
#    reading it for the first time takes is told apart from the checks.
# 4. The example, in the toolchain's container on that network. If the run
#    fails once the Ollama has started, its log is printed.
# 5. What the run spent: how long each step took, the image's size unpacked,
#    and the free disk before the image was fetched and after the checks.
#
# The containers, the model in the Ollama's, and the network are removed by
# name when the run ends, however it ends.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
source "$ROOT/scripts/ci-image.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "test-ollama-live.sh runs on Docker, as CI does, and reaches its Ollama by name on a network of the run's own; the runtime here is $RT" >&2
  exit 2
}
ollama_model_script=cli/internal/launcher/scripts/ollama-model.sh
[[ -f "$ollama_model_script" ]] || {
  echo "$ollama_model_script is not checked out: git submodule update --init cli" >&2
  exit 2
}
toolchain_image="$(ci_image copy rust)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bash "$ROOT/build-tools/checkout-protocol.sh" "$bundle" "$ROOT/protocol"

network="xynolog-ollama-live-$$"
ollama="xynolog-ollama-live-ollama-$$"
cargo="xynolog-ollama-live-cargo-$$"
asking="xynolog-ollama-live-asking-$$"
cargo_local="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-rust-sdk.XXXXXX")"
remove() {
  local status=$?
  if [[ $status -ne 0 ]] && docker container inspect "$ollama" >/dev/null 2>&1; then
    echo "The Ollama's log:" >&2
    docker logs --tail 200 "$ollama" >&2 2>&1 || true
  fi
  docker rm --force --volumes "$cargo" "$asking" "$ollama" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
  rm -rf "$cargo_local"
}
trap remove EXIT
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$cargo_local"

cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
mkdir -p "$cache/registry" "$cache/target"

# timed <what> <command> [argument ...]: runs the command, and keeps how long
# it took for what the run says it spent.
spent=()
timed() {
  local what="$1" began=$SECONDS status=0
  shift
  "$@" || status=$?
  spent+=("$((SECONDS - began)) s, $what")
  return "$status"
}

# toolchain <script>: <script>, in the toolchain's container, in
# packages/rust of a copy of the checkout, on the run's network.
toolchain() {
  docker run --rm --name "$cargo" --network "$network" --memory 6g \
    --volume "$ROOT:/source:ro" \
    --volume "$cargo_local:/sdk/cargo-local:ro" \
    --volume "$cache/registry:/usr/local/cargo/registry" \
    --volume "$cache/target:/target" \
    --env CARGO_TARGET_DIR=/target \
    --env CARGO_INCREMENTAL=0 \
    "$toolchain_image" \
    bash -euc '
      mkdir /tmp/images
      tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
        | tar -C /tmp/images -xf -
      cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
      cd /tmp/images/packages/rust
      '"$1"
}

# ask <path> [curl's argument ...]: what the Ollama answers at the path, asked
# from the toolchain's image, which has curl. Fails unless it answers a 2xx.
ask() {
  local path="$1"
  shift
  docker run --rm --name "$asking" --network "$network" "$toolchain_image" \
    curl --silent --show-error --fail-with-body "$@" "http://$ollama:11434$path"
}

# fetched: the Ollama's image, in Docker's store: pulled, or built where
# ghcr.io has none of this version yet.
fetched() {
  ollama_image="$(ci_image built ollama)"
}

# pulled: the model, pulled into the Ollama, which says so in its answer.
pulled() {
  local answer status=0
  answer="$(ask /api/pull --data "{\"model\":\"$model\",\"stream\":false}")" || status=$?
  [[ $status -eq 0 && "$answer" == *'"status":"success"'* ]] || {
    echo "The Ollama did not pull $model: $answer" >&2
    return 1
  }
}

# free_disk: what is free where Docker keeps its images and containers.
free_disk() {
  docker run --rm "$toolchain_image" df --human-readable --output=avail / | tail -n 1 | tr -d ' '
}

docker network create "$network" >/dev/null

echo "==> The example, built"
timed "building the example" \
  toolchain 'cargo build -p xynolog-inference-drivers --example ollama_live --locked'

model="$(sh "$ollama_model_script")"
free_before="$(free_disk)"
timed "fetching the image" fetched
echo "==> The Ollama: $ollama_image"
docker run --detach --name "$ollama" --network "$network" "$ollama_image" >/dev/null
ask /api/version --retry 120 --retry-delay 1 --retry-max-time 120 --retry-all-errors || {
  echo "The Ollama did not answer /api/version within two minutes" >&2
  exit 1
}
echo
unpacked="$(docker exec "$ollama" du --summarize --one-file-system --human-readable / | cut -f 1)"

echo "==> Its model: $model"
timed "pulling the model" pulled
# The one model it holds, with its digest and its size: the tag may move.
ask /api/tags
echo
timed "loading the model for the first time" ask /api/generate --data "{\"model\":\"$model\"}"
echo

echo "==> The driver"
status=0
timed "the checks, with their container's start and each loading of the model for another window" \
  toolchain "cargo run -p xynolog-inference-drivers --example ollama_live --locked -- 'http://$ollama:11434' '$model'" \
  || status=$?

echo "==> What the run spent"
printf '%s\n' "${spent[@]}"
echo "The image is $unpacked unpacked"
echo "Free disk: $free_before before the image was fetched, $(free_disk) after the checks"

exit "$status"
