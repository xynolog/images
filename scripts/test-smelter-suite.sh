#!/usr/bin/env bash
# test-smelter-suite.sh — Protocol's Smelter conformance suite
# (conformance/ocaml/smelter) against the Smelter image (`make
# test-smelter-suite`): the suite starts the image's own command, behind a
# real gateway and a real Archivist, beside a real Qdrant, and holds it to
# contract/SMELTER.md. Protocol is the commit the SDK bundle was built from.
#
# 1. The Smelter's, the gateway's, the Archivist's and the dispatcher's images
#    (build-session.sh), which stages the SDK bundle and checks Protocol out
#    at protocol/.
# 2. The implementations file, from those images' Dockerfiles
#    (smelter-suite-implementations.py), and the harness, built on the Alpine
#    release the Smelter's image carries (tests/smelter-suite/harness.Dockerfile),
#    both under .local/smelter-suite.
# 3. The test image, FROM the Smelter's image (tests/smelter-suite/Dockerfile),
#    with each Rust service's binary at the program its image's CMD names
#    (image_command.py). Each image is the tag local-image.sh gives it.
# 4. A Qdrant of the run's own, the image cli's qdrant-image.sh prints at the
#    commit the cli submodule pins, with its API key and its JWT access control
#    on, as the launcher runs one; and the suite, in the test image, beside it
#    on a network of the run's own. Both are removed when the run ends.
#
# On GitHub Actions the harness's layers come from and go to GitHub's cache,
# as the Rust images' do (build-session.sh); the job's builder loads what it
# builds into Docker's image store, and the test image is built by Docker's
# own builder, the one that reads that store.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "test-smelter-suite.sh runs on Docker, as CI does: it exports a build's files and reads images Docker's store holds; the runtime here is $RT" >&2
  exit 2
}
qdrant_image_script=cli/internal/launcher/scripts/qdrant-image.sh
[[ -f "$qdrant_image_script" ]] || {
  echo "$qdrant_image_script is not checked out: git submodule update --init cli" >&2
  exit 2
}

bash scripts/build-session.sh smelter gateway archivist dispatcher

work=.local/smelter-suite
rm -rf "$work"
mkdir -p "$work"
python3 scripts/smelter-suite-implementations.py > "$work/implementations.json"
cat "$work/implementations.json"

smelter_image="$(scripts/local-image.sh smelter)"
# The release's major and minor version: the branch whose packages, musl
# among them, the Smelter's image and the harness are both built from.
alpine_release="$(docker run --rm --entrypoint cat "$smelter_image" /etc/alpine-release)"
alpine_release="${alpine_release%.*}"
[[ "$alpine_release" =~ ^[0-9]+\.[0-9]+$ ]] || {
  echo "$smelter_image's /etc/alpine-release names no Alpine release the harness can be built on: $alpine_release" >&2
  exit 1
}
echo "The Smelter's image is on Alpine $alpine_release"

harness_cache=()
test_image_builder=()
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
  harness_cache=(--cache-from type=gha,scope=smelter-suite-harness --cache-to type=gha,scope=smelter-suite-harness,mode=max)
  test_image_builder=(--builder default)
fi
docker build ${harness_cache[@]+"${harness_cache[@]}"} --output "type=local,dest=$work/harness" \
  --build-arg "ALPINE_RELEASE=$alpine_release" \
  --file tests/smelter-suite/harness.Dockerfile .

# program <service>: the program the service's image runs, the first word of
# its command, which is where its image keeps the binary.
program() {
  local line
  line="$(python3 scripts/image_command.py command "$1")" || exit 1
  [[ "${line%% *}" == /* ]] || {
    echo "$1's image runs ${line%% *}, not a binary at an absolute path the test image can copy it to" >&2
    exit 1
  }
  echo "${line%% *}"
}
gateway_program="$(program gateway)"
archivist_program="$(program archivist)"
dispatcher_program="$(program dispatcher)"

test_image=xynolog-smelter-suite:local
docker build ${test_image_builder[@]+"${test_image_builder[@]}"} \
  --build-arg "SMELTER_IMAGE=$smelter_image" \
  --build-arg "GATEWAY_IMAGE=$(scripts/local-image.sh gateway)" \
  --build-arg "ARCHIVIST_IMAGE=$(scripts/local-image.sh archivist)" \
  --build-arg "DISPATCHER_IMAGE=$(scripts/local-image.sh dispatcher)" \
  --build-arg "GATEWAY_PROGRAM=$gateway_program" \
  --build-arg "ARCHIVIST_PROGRAM=$archivist_program" \
  --build-arg "DISPATCHER_PROGRAM=$dispatcher_program" \
  --file tests/smelter-suite/Dockerfile --tag "$test_image" .

qdrant_image="$(sh "$qdrant_image_script")"
echo "Qdrant: $qdrant_image"
network="xynolog-smelter-suite-$$"
qdrant="xynolog-smelter-suite-qdrant-$$"
# The key the run's Qdrant is started with, from which the suite mints each
# service's token. The Qdrant is the run's alone, and gone when it ends.
key=smelter-suite
remove() {
  docker rm --force "$qdrant" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap remove EXIT
docker network create "$network" >/dev/null
docker run --detach --name "$qdrant" --network "$network" \
  --env QDRANT__SERVICE__API_KEY="$key" --env QDRANT__SERVICE__JWT_RBAC=true \
  "$qdrant_image" >/dev/null

# The suite is told where its Qdrant is and the key it was started with, and
# starts once that Qdrant says it is ready: within two minutes, or the run
# fails.
docker run --rm --network "$network" \
  --env QDRANT_HOST="$qdrant" --env QDRANT_API_KEY="$key" \
  "$test_image" sh -euc '
    tries=0
    until wget -q -O /dev/null "http://$QDRANT_HOST:6333/readyz"; do
      tries=$((tries + 1))
      if [ "$tries" -ge 120 ]; then
        echo "Qdrant at $QDRANT_HOST did not say it was ready within two minutes" >&2
        exit 1
      fi
      sleep 1
    done
    exec xynolog-conformance smelter --implementations /opt/xynolog/smelter-suite/implementations.json'
