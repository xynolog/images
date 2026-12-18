#!/usr/bin/env bash
# test-service-suites.sh — Protocol's conformance suites for images' services
# (`make test-service-suites`), each against its service's image: a suite
# starts the image's own command, beside real Rust services, a real broker
# and the stores it needs, and holds it to the contract Protocol states for
# it. Protocol is the commit the SDK bundle was built from.
#
#   scripts/test-service-suites.sh [suite ...]
#
# A suite is named as its service and its image are. With none named, every
# suite SUITES lists runs, in that order. Each suite runs whether or not one
# before it failed, and the run fails when any did, naming which.
#
# 1. The suites' images and the Rust services' (build-session.sh), which
#    stages the SDK bundle and checks Protocol out at protocol/.
# 2. The implementations file, from those images' Dockerfiles
#    (service-suites-implementations.py), and the harness, built on each
#    Alpine release the suites' images carry
#    (tests/service-suites/harness.Dockerfile), all under
#    .local/service-suites.
# 3. A test image for each suite, FROM its service's image
#    (tests/service-suites/Dockerfile), with each Rust service the suites
#    start at the program its image's CMD names (image_command.py), and the
#    broker's nats-server, from the image cli's nats-image.sh prints. Each
#    image is the tag local-image.sh gives it.
# 4. The stores the suites need, on a network of the run's own: each the
#    image cli's script for it prints, at the commit the cli submodule pins,
#    run as the launcher runs it, in the memory the launcher's row for it
#    gives it. A Neo4j's default database is the one the harness prints for
#    the suites. Then each suite, in its test image, on that network, once
#    each store it needs answers that it is ready. The stores and the network
#    are removed when the run ends.
#
# On GitHub Actions the harness's layers come from GitHub's cache, and a run
# on main puts them there, as with the Rust images' (gha-cache.sh,
# build-session.sh); the job's builder loads what it builds into Docker's
# image store, and the test images are built by Docker's own builder, the one
# that reads that store.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "test-service-suites.sh runs on Docker, as CI does: it exports a build's files and reads images Docker's store holds; the runtime here is $RT" >&2
  exit 2
}

# The suites, in the order they run.
SUITES=(smelter gateway dispatcher archivist weaver)
# The Rust services the suites start beside the one each holds. Each binary is
# static, so every test image carries all three.
STARTED=(gateway archivist dispatcher)

# stores <suite>: the stores the suite runs beside, which the run starts.
stores() {
  case "$1" in
    smelter) echo qdrant ;;
    weaver) echo neo4j ;;
    gateway | dispatcher | archivist) ;;
  esac
}

cli_scripts=cli/internal/launcher/scripts
cli_descriptors=cli/internal/launcher/descriptors.go
for file in "$cli_scripts/nats-image.sh" "$cli_scripts/qdrant-image.sh" "$cli_scripts/neo4j-image.sh" "$cli_descriptors"; do
  [[ -f "$file" ]] || {
    echo "$file is not checked out: git submodule update --init cli" >&2
    exit 2
  }
done

if (($# == 0)); then set -- "${SUITES[@]}"; fi
suites=()
for suite in "$@"; do
  [[ " ${SUITES[*]} " == *" $suite "* ]] || {
    echo "No suite here holds $suite. The suites: ${SUITES[*]}" >&2
    exit 2
  }
  suites+=("$suite")
done

read -r -a images < <(printf '%s\n' "${STARTED[@]}" "${suites[@]}" | awk '!seen[$0]++' | paste -sd ' ' -)
bash scripts/build-session.sh "${images[@]}"

work=.local/service-suites
rm -rf "$work"
mkdir -p "$work"
python3 scripts/service-suites-implementations.py > "$work/implementations.json"
cat "$work/implementations.json"

# alpine_release <image>: the major and minor version of the Alpine release
# the image is built on: the branch whose packages, musl among them, the
# harness its suite runs is built from.
alpine_release() {
  local release
  release="$(docker run --rm --entrypoint cat "$1" /etc/alpine-release)"
  release="${release%.*}"
  [[ "$release" =~ ^[0-9]+\.[0-9]+$ ]] || {
    echo "$1's /etc/alpine-release names no Alpine release the harness can be built on: $release" >&2
    exit 1
  }
  echo "$release"
}
# The release of each suite's image, by the suite's place in suites.
releases=()
for suite in "${suites[@]}"; do
  release="$(alpine_release "$(scripts/local-image.sh "$suite")")"
  echo "The $suite image is on Alpine $release"
  releases+=("$release")
done

for release in $(printf '%s\n' "${releases[@]}" | sort -u); do
  harness_cache=()
  if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
    read -r -a harness_cache <<< "$(scripts/gha-cache.sh "service-suites-harness-$release")"
  fi
  docker build ${harness_cache[@]+"${harness_cache[@]}"} --output "type=local,dest=$work/harness-$release" \
    --build-arg "ALPINE_RELEASE=$release" \
    --file tests/service-suites/harness.Dockerfile .
done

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

nats_image="$(sh "$cli_scripts/nats-image.sh")"
echo "NATS: $nats_image"

test_image_builder=()
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
  test_image_builder=(--builder default)
fi
# test_image <suite>: the tag of the image its suite runs in.
test_image() {
  echo "xynolog-service-suite-$1:local"
}
for index in "${!suites[@]}"; do
  suite="${suites[$index]}"
  docker build ${test_image_builder[@]+"${test_image_builder[@]}"} \
    --build-arg "SERVICE_IMAGE=$(scripts/local-image.sh "$suite")" \
    --build-arg "GATEWAY_IMAGE=$(scripts/local-image.sh gateway)" \
    --build-arg "ARCHIVIST_IMAGE=$(scripts/local-image.sh archivist)" \
    --build-arg "DISPATCHER_IMAGE=$(scripts/local-image.sh dispatcher)" \
    --build-arg "NATS_IMAGE=$nats_image" \
    --build-arg "GATEWAY_PROGRAM=$gateway_program" \
    --build-arg "ARCHIVIST_PROGRAM=$archivist_program" \
    --build-arg "DISPATCHER_PROGRAM=$dispatcher_program" \
    --build-arg "ALPINE_RELEASE=${releases[$index]}" \
    --file tests/service-suites/Dockerfile --tag "$(test_image "$suite")" .
done

network="xynolog-service-suites-$$"
qdrant="xynolog-service-suites-qdrant-$$"
neo4j="xynolog-service-suites-neo4j-$$"
# The secret the run's stores are started with: its Qdrant's key, from which
# the Smelter's suite mints each service's token, and its Neo4j's password.
# The stores are the run's alone, and gone when it ends.
key=service-suites
remove() {
  docker rm --force "$qdrant" >/dev/null 2>&1 || true
  docker rm --force "$neo4j" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap remove EXIT
docker network create "$network" >/dev/null

# launcher_memory <role> <driver>: the memory the launcher runs the store in
# (--memory), from its row of cli's internal/launcher/descriptors.go, where
# cli's scripts read its image.
launcher_memory() {
  local memory
  memory="$(sed -n "s/^.*role: \"$1\", driver: \"$2\",.* mem: \"\([^\"]*\)\".*\$/\1/p" "$cli_descriptors")"
  [[ -n "$memory" ]] || {
    echo "$cli_descriptors has no $1 row with driver \"$2\" and a mem" >&2
    exit 1
  }
  echo "$memory"
}

needed=" $(for suite in "${suites[@]}"; do stores "$suite"; done | sort -u | paste -sd ' ' -) "
if [[ "$needed" == *" qdrant "* ]]; then
  qdrant_image="$(sh "$cli_scripts/qdrant-image.sh")"
  qdrant_memory="$(launcher_memory vectors qdrant)"
  echo "Qdrant: $qdrant_image, in $qdrant_memory"
  docker run --detach --name "$qdrant" --network "$network" --memory "$qdrant_memory" \
    --env QDRANT__SERVICE__API_KEY="$key" --env QDRANT__SERVICE__JWT_RBAC=true \
    "$qdrant_image" >/dev/null
fi
if [[ "$needed" == *" neo4j "* ]]; then
  neo4j_image="$(sh "$cli_scripts/neo4j-image.sh")"
  neo4j_memory="$(launcher_memory graph neo4j)"
  # The database the suites keep their graph in, which their Neo4j must
  # already hold: the harness prints it, from Protocol's tables, and every
  # test image holds the same harness.
  database="$(docker run --rm "$(test_image "${suites[0]}")" xynolog-conformance suite-database)"
  echo "Neo4j: $neo4j_image, in $neo4j_memory, its default database $database"
  NEO4J_AUTH="neo4j/$key" docker run --detach --name "$neo4j" --network "$network" --memory "$neo4j_memory" \
    --env NEO4J_ACCEPT_LICENSE_AGREEMENT=yes --env NEO4J_AUTH \
    --env NEO4J_initial_dbms_default__database="$database" \
    "$neo4j_image" >/dev/null
fi

# ready <suite> <store>: whether the store says it is ready within the
# seconds it is given, asked from the suite's test image on the run's
# network. Its answer is fetched with the store's wget arguments, and must be
# a success that holds what the store's holds names. A store that is not
# ready is named, with its log, and its last answer.
ready() {
  local suite="$1" store="$2" container seconds holds
  local -a fetch
  case "$store" in
    qdrant)
      container="$qdrant" seconds=120 holds=
      fetch=("http://$qdrant:6333/readyz")
      ;;
    neo4j)
      # The suites' database answers a statement, over the Query API with the
      # password: not just a port that opens. A statement that fails as it
      # runs is answered 202 too, so the answer must hold its value.
      container="$neo4j" seconds=300 holds='"values":[[1]]'
      fetch=(--header "Authorization: Basic $(printf 'neo4j:%s' "$key" | base64)"
        --header 'Content-Type: application/json' --header 'Accept: application/json'
        --post-data '{"statement":"RETURN 1"}' "http://$neo4j:7474/db/$database/query/v2")
      ;;
  esac
  docker run --rm --network "$network" "$(test_image "$suite")" sh -euc '
    holds="$2"
    deadline=$(($(date +%s) + $1))
    shift 2
    until answer="$(wget -q -T 10 -O - "$@" 2>/dev/null)" && case "$answer" in *"$holds"*) ;; *) false ;; esac; do
      if [ "$(date +%s)" -ge "$deadline" ]; then
        wget -T 10 -O - "$@" || true
        exit 1
      fi
      sleep 1
    done' sh "$seconds" "$holds" "${fetch[@]}" || {
    echo "The $store did not say it was ready within $seconds seconds. Its log:" >&2
    docker logs --tail 100 "$container" >&2 2>&1 || true
    return 1
  }
}

# run <suite>: the suite, in its test image on the run's network, told where
# each store it runs beside is, once each of them says it is ready.
run() {
  local suite="$1" store environment=()
  for store in $(stores "$suite"); do
    ready "$suite" "$store" || return 1
    case "$store" in
      qdrant) environment+=(--env "QDRANT_HOST=$qdrant" --env "QDRANT_API_KEY=$key") ;;
      neo4j) environment+=(--env "NEO4J_HOST=$neo4j" --env "NEO4J_PASSWORD=$key") ;;
    esac
  done
  docker run --rm --network "$network" ${environment[@]+"${environment[@]}"} "$(test_image "$suite")" \
    xynolog-conformance "$suite" --implementations /opt/xynolog/service-suites/implementations.json
}

failed=()
for suite in "${suites[@]}"; do
  echo "==> Protocol's $suite suite, against the $suite image"
  run "$suite" || failed+=("$suite")
done
if ((${#failed[@]})); then
  echo "Failed: Protocol's ${failed[*]} suite(s), of ${suites[*]}" >&2
  exit 1
fi
echo "Passed: Protocol's ${suites[*]} suite(s)"
