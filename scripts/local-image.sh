#!/bin/sh
# local-image.sh <service> — the tag a local build gives the service's image:
# the one build-session.sh builds, clean.sh removes and test-service-suites.sh
# builds its test images from. Nothing publishes it.
set -eu
USAGE="usage: local-image.sh <service>"
SERVICE="${1:?$USAGE}"
test "$#" -eq 1 || { echo "$USAGE" >&2; exit 2; }
echo "ghcr.io/xynolog/xynolog-$SERVICE:local"
