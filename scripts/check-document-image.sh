#!/bin/sh
# check-document-image.sh <service> <image> [runtime] — what the image of a
# Rust service that only reads a configuration document promises (the
# dispatcher's, the Archivist's, the Smelter's, the Weaver's, the Librarian's),
# checked against a built image:
#
#   1. No source: nothing that is Rust or TypeScript source, a Cargo file, a
#      build tree, node_modules or the spec (the spec is inside the binary).
#   2. No Node: the image runs a binary, and carries no runtime to run anything else.
#   3. Run as the image says, with no document mounted where its CMD tells it
#      to read one, it refuses promptly and by name — exit 1, naming the
#      document it cannot read — rather than waiting on a broker or a gateway.
#      Prompt is START_BOUND_MS, from spawning its command to its exit,
#      measured inside the container. The Smelter's binary names PDFium and
#      the GCC runtime as libraries it needs, so its refusal is also the
#      loader finding both.
#   4. The Smelter's alone: it has the `tesseract` program, with its English
#      data.
#
# Run by the local-build session once every image is built, so nothing else builds
# while it times the refusal, and by the image publish workflow before it
# pushes.
set -eu

SERVICE="${1:?usage: check-document-image.sh <service> <image> [runtime]}"
IMAGE="${2:?usage: check-document-image.sh <service> <image> [runtime]}"
RT="${3:-docker}"
COMMAND=$(python3 "$(dirname "$0")/image_command.py" command "$SERVICE")

# The gateway image's start bound, read from check-gateway-image.sh, which
# states it and why: a refusal reads one file and exits, and takes no longer
# than a start.
START_BOUND_MS=$(sed -n 's/^START_BOUND_MS=\([0-9][0-9]*\)$/\1/p' "$(dirname "$0")/check-gateway-image.sh")
if [ -z "$START_BOUND_MS" ]; then
  echo "✗ $(dirname "$0")/check-gateway-image.sh states no START_BOUND_MS"
  exit 1
fi

# As root: the promise covers the whole image, including what the image's own
# user cannot read (as that user, find stops at /root).
found=$("$RT" run --rm --user 0 --entrypoint /bin/sh "$IMAGE" -c '
  find / \( -path /proc -o -path /sys -o -path /dev \) -prune -o \
    \( -name "*.rs" -o -name "Cargo.toml" -o -name "Cargo.lock" -o -name "*.ts" -o -name "*.js" -o -name "*.mjs" -o -name "*.cjs" \
       -o -name node -o \( -type d \( -name target -o -name node_modules -o -name specs \) \) \) -print')
if [ -n "$found" ]; then
  echo "✗ $IMAGE carries source, build output or Node:"
  echo "$found" | head -20
  exit 1
fi
echo "✓ $IMAGE carries no source and no Node"

# The script runs, and expands, inside the container: the command's output,
# then a last line of its exit status and how long it ran.
# shellcheck disable=SC2016
out=$("$RT" run --rm --entrypoint /bin/sh -e COMMAND="$COMMAND" "$IMAGE" -c '
  read spawned _ < /proc/uptime
  # shellcheck disable=SC2086
  /usr/local/bin/boot.sh $COMMAND 2>&1
  status=$?
  read exited _ < /proc/uptime
  awk -v from="$spawned" -v to="$exited" -v status="$status" "BEGIN { printf \"\\n%d %d\", status, (to - from) * 1000 }"')
log=$(echo "$out" | sed '$d')
last=$(echo "$out" | tail -1)
status=${last% *}
ms=${last#* }
if [ "$status" != 1 ]; then
  echo "✗ $IMAGE with no document exited $status, not 1:"
  echo "$log"
  exit 1
fi
if ! echo "$log" | grep -qF "Cannot read the $SERVICE's configuration document"; then
  echo "✗ $IMAGE with no document did not refuse by name:"
  echo "$log"
  exit 1
fi
echo "✓ $IMAGE with no document refuses by name: $(echo "$log" | head -1)"
if [ "$ms" -gt "$START_BOUND_MS" ]; then
  echo "✗ $IMAGE refused ${ms} ms after its command started; the bound is ${START_BOUND_MS} ms"
  exit 1
fi
echo "✓ $IMAGE refused ${ms} ms after its command started (bound ${START_BOUND_MS} ms)"

# What follows is promised of the smelter's image alone.
if [ "$SERVICE" != smelter ]; then
  exit 0
fi

# The program names the directory of its data, and then each language it has
# data for, on a line of its own.
if ! listed=$("$RT" run --rm --entrypoint /bin/sh "$IMAGE" -c 'tesseract --list-langs' 2>&1); then
  echo "✗ $IMAGE has no tesseract program that lists its data:"
  echo "$listed"
  exit 1
fi
if ! echo "$listed" | grep -qx eng; then
  echo "✗ $IMAGE has the tesseract program, and no English data for it:"
  echo "$listed"
  exit 1
fi
echo "✓ $IMAGE has the tesseract program with its English data: $(echo "$listed" | head -1)"
