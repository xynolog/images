#!/bin/sh
# launcher-memory.sh <role> <driver> — the memory the launcher runs a store
# in, printed as `docker run --memory` takes it: from the store's row of the
# cli submodule's internal/launcher/descriptors.go, the row cli's
# neo4j-image.sh and qdrant-image.sh read its image from.
#
# What runs a store as the launcher does asks here, so the row is read in one
# place and one way: scripts/test-service-suites.sh, test-bolt-live.sh and
# test-neo4j-live.sh.
#
# A descriptors file that is not checked out, or that has no row of that
# role and driver with a memory, prints nothing and fails.
set -eu
ROLE="${1:?usage: launcher-memory.sh <role> <driver>}"
DRIVER="${2:?usage: launcher-memory.sh <role> <driver>}"
cd "$(dirname "$0")/.."

descriptors=cli/internal/launcher/descriptors.go
[ -f "$descriptors" ] || {
  echo "$descriptors is not checked out: git submodule update --init cli" >&2
  exit 1
}
memory="$(sed -n "s/^.*role: \"$ROLE\", driver: \"$DRIVER\",.* mem: \"\([^\"]*\)\".*\$/\1/p" "$descriptors")"
[ -n "$memory" ] || {
  echo "$descriptors has no $ROLE row with driver \"$DRIVER\" and a mem" >&2
  exit 1
}
echo "$memory"
