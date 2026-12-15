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
#    (smelter-suite-implementations.py), and the harness, built on Alpine
#    (tests/smelter-suite/harness.Dockerfile), both under .local/smelter-suite.
# 3. The test image, FROM the Smelter's image (tests/smelter-suite/Dockerfile).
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

harness_cache=()
test_image_builder=()
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
  harness_cache=(--cache-from type=gha,scope=smelter-suite-harness --cache-to type=gha,scope=smelter-suite-harness,mode=max)
  test_image_builder=(--builder default)
fi
docker build ${harness_cache[@]+"${harness_cache[@]}"} --output "type=local,dest=$work/harness" \
  --file tests/smelter-suite/harness.Dockerfile .

test_image=xynolog-smelter-suite:local
docker build ${test_image_builder[@]+"${test_image_builder[@]}"} \
  --build-arg SMELTER_IMAGE=ghcr.io/xynolog/xynolog-smelter:local \
  --build-arg GATEWAY_IMAGE=ghcr.io/xynolog/xynolog-gateway:local \
  --build-arg ARCHIVIST_IMAGE=ghcr.io/xynolog/xynolog-archivist:local \
  --build-arg DISPATCHER_IMAGE=ghcr.io/xynolog/xynolog-dispatcher:local \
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
