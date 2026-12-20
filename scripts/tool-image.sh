#!/bin/sh
# tool-image.sh typst — the image the worker's Dockerfile copies the typst
# compiler from, printed: from its one `COPY --from=<typst image>` line.
#
# That Dockerfile line is the one place the compiler's version is written, and
# the line Dependabot bumps. What runs the compiler outside the image asks here,
# so the line is read in one place and one way: scripts/test-rust.sh.
#
# A Dockerfile with no such line or more than one prints nothing and fails.
set -eu
[ "${1:-}" = typst ] || { echo "usage: tool-image.sh typst" >&2; exit 2; }
cd "$(dirname "$0")/.."

named=$(sed -n 's|^COPY --from=\([^ ]*typst[^ ]*\) .*$|\1|p' worker/Dockerfile)
case "$named" in
  '' | *"
"*)
    echo "tool-image.sh: worker/Dockerfile does not copy typst from one image: ${named:-none}" >&2
    exit 1
    ;;
esac
echo "$named"
