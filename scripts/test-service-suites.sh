#!/usr/bin/env bash
# test-service-suites.sh [suite ...] — Protocol's conformance suites for
# images' services, from nothing (`make test-service-suites`): the images they
# need (build-session.sh), the harness (build-service-suites-harness.sh), then
# the suites (run-service-suites.sh, which says what a suite is). With none
# named, every suite. CI runs the three in jobs of their own, a job to a suite.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"

read -r -a images < <(scripts/run-service-suites.sh --images "$@" | paste -sd ' ' -)
((${#images[@]})) || exit 2
bash scripts/build-session.sh "${images[@]}"
bash scripts/build-service-suites-harness.sh "$@"
bash scripts/run-service-suites.sh "$@"
