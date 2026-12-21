#!/bin/bash
set -euo pipefail

# Audit: every service image is supervision-CAPABLE and orchestrator-native.
#
# The image half of a split gate. Supervision is decided per RUN by the
# launcher (XYNOLOG_SUPERVISE), so this gate can only prove an image is
# CAPABLE of it: tini as PID 1, a boot entrypoint that branches on the flag,
# the shared supervisor on board, and a conventional exec-form CMD (`node`
# on an entry module, or a Rust service's binary) — the single statement of
# what the image runs, in both modes. The launcher
# half (launcher_test.go) proves local runs actually pass the flag; landing
# one half without the other is silent unsupervised operation.
#
# The supervisor is at one path in every image, /usr/local/bin/supervise,
# which boot.sh execs. Which program is there is read from the Dockerfile: an
# image with a stage FROM the Rust builders' toolchain
# (`FROM ${RUST_BUILDER_IMAGE}`) copies the Rust supervisor there from its
# `supervisor` stage (packages/rust/supervisor, built alike in every Rust
# image: lint:rust-images), and not the script; every other image copies
# shared/supervise.sh there.
#
# Also fails on: a second copy of supervise.sh/boot.sh (two supervisors is
# two policies), a CMD that runs the supervisor directly (it defeats every
# orchestrator's restart policy), and any mention of SUPERVISE_ENTRY (the
# entry path lives in CMD alone).
#
# Exit code: 0 if clean, 1 if violations found.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

SHARED="shared/supervise.sh"
BOOT="shared/boot.sh"
SUPERVISE="/usr/local/bin/supervise"
BINARY_COPY="COPY --from=supervisor /xynolog-supervisor $SUPERVISE"
SCRIPT_COPY="COPY $SHARED $SUPERVISE"
# No exemption list, deliberately, and none for the browser: that a static
# server has nothing in flight to lose is an argument about the death record,
# not one against the restart. Every service image is supervised; an
# exemption list is where the next one would hide.

FAIL=0
[ -f "$SHARED" ] || { echo "❌ supervision: $SHARED is missing"; FAIL=1; }
[ -f "$BOOT" ]   || { echo "❌ supervision: $BOOT is missing"; FAIL=1; }

# boot.sh execs the one path, and names no shell before it: the program there
# is the binary, or the script by its own #!/bin/sh.
if ! sed 's/^[[:space:]]*//' "$BOOT" | grep -qxF "exec $SUPERVISE \"\$@\""; then
  echo "❌ supervision: $BOOT does not exec $SUPERVISE \"\$@\""
  FAIL=1
fi

for stem in supervise boot; do
  copies=$(git ls-files ":(glob)**/${stem}*.sh" | grep -vxF "shared/${stem}.sh" || true)
  if [ -n "$copies" ]; then
    echo "❌ supervision: $(echo "$copies" | wc -l | tr -d ' ') copy/copies of ${stem}.sh outside shared/ — two supervisors is two policies"
    echo "$copies" | sed 's/^/     /'
    FAIL=1
  fi
done

checked=0
for df in */Dockerfile; do
  checked=$((checked + 1))

  if grep -q '^FROM ${RUST_BUILDER_IMAGE} ' "$df"; then
    grep -qxF "$BINARY_COPY" "$df" || { echo "❌ supervision: $df builds Rust and does not $BINARY_COPY"; FAIL=1; }
    if grep -qF "$SHARED" "$df"; then
      echo "❌ supervision: $df builds Rust and copies $SHARED; a Rust image carries the Rust supervisor alone"
      FAIL=1
    fi
  else
    grep -qxF "$SCRIPT_COPY" "$df" || { echo "❌ supervision: $df does not $SCRIPT_COPY"; FAIL=1; }
  fi
  grep -qxF "COPY $BOOT /usr/local/bin/boot.sh" "$df" || { echo "❌ supervision: $df does not COPY $BOOT /usr/local/bin/boot.sh"; FAIL=1; }
  # Its own Dockerfile installs tini, or the one its last stage is FROM does.
  installs=$(python3 scripts/image_arguments.py recipe "$(dirname "$df")" | jq -r '.installs[]')
  # shellcheck disable=SC2086 # a path a word
  grep -qE '^RUN .*apk add [^&|;]*tini' $installs || { echo "❌ supervision: neither $df nor what it is FROM installs tini"; FAIL=1; }

  # PID 1 is tini, exec'ing the shared boot script.
  if ! grep -qE '^ENTRYPOINT \["/sbin/tini", "--", "/usr/local/bin/boot\.sh"\]$' "$df"; then
    echo "❌ supervision: $df has no tini→boot ENTRYPOINT"
    FAIL=1
  fi

  # CMD is the conventional exec form a Kubernetes user expects to see, and
  # the ONLY statement of the entry path.
  if ! grep -qE '^CMD \[("node", "/[^"]+\.js"|"/usr/local/bin/[a-z-]+")(, "[^"]+")*\]$' "$df"; then
    echo "❌ supervision: $df has no exec-form CMD [\"node\", \"<entry>.js\", <args>...] or [\"/usr/local/bin/<binary>\", <args>...]"
    FAIL=1
  fi
  if sed -n '/^CMD/,$p' "$df" | grep -qE "$SUPERVISE\"|supervise\.sh"; then
    echo "❌ supervision: $df runs the supervisor from CMD; supervision is the launcher's per-run decision"
    FAIL=1
  fi
  if grep -q "SUPERVISE_ENTRY" "$df"; then
    echo "❌ supervision: $df mentions SUPERVISE_ENTRY; the entry path is stated once, in CMD"
    FAIL=1
  fi

  for var in SUPERVISE_NAME SUPERVISE_PROBE; do
    grep -q "$var" "$df" || { echo "❌ supervision: $df sets no $var"; FAIL=1; }
  done
done

if [ "$FAIL" -eq 0 ]; then
  echo "✅ supervision clean ($checked service images: tini→boot ENTRYPOINT, exec-form CMD, the supervisor at $SUPERVISE, Rust's in every Rust image)"
fi
exit "$FAIL"
