#!/bin/sh
# boot.sh — the shared image entrypoint, exec'd by tini as PID 1, so orphaned
# processes are reaped in both modes. The image CMD arrives as "$@" — the
# single statement of what this image runs, in both modes.
#
# XYNOLOG_SUPERVISE (set by the launcher, for local placement only) chooses
# per RUN: non-empty wraps the command in the image's supervisor, at
# /usr/local/bin/supervise in every image (scripts/audit-supervision.sh says
# which program is there); unset runs it directly, so a published image
# behaves like a conventional container — one process, exits when it dies,
# restarted by the caller's own policy.
if [ -n "${XYNOLOG_SUPERVISE:-}" ]; then
  exec /usr/local/bin/supervise "$@"
fi
exec "$@"
